//! Zone -> glTF export: which objects go in, the scene's nodes and placed props. See AGENTS.md "Conversion".
//!
//! `bulbs`: our lightbulbs on the wall lamps; `material`: the plain glTF materials; `layered`: materials composed by a
//! shader recipe; `mesh`: mesh decoding and the glTF meshes.

mod bulbs;
mod cloth;
mod layered;
mod material;
mod mesh;

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::{
    geometry::{Bounds, Vec3, bounds, centre, point, sub},
    gltf::Gltf,
    io_error,
    lists::{self, Faces},
    pak::Archive,
    recipes::{self, Recipes},
    rules::{Instance, Var, ZoneObjects},
    scene::{self, Material, SceneObject},
    textures::{self as tx, Texture},
};
use crate::world::tags::{NoCollision, Tagged};
use material::MatInfo;
use mesh::{MeshData, metres_per_uv};

pub type Textures = HashMap<u32, Arc<Texture>>;

/// Statistics of one scene export, in print order.
pub type Stats = IndexMap<&'static str, usize>;

/// Alternate states: objects (from different creation variables) whose bounds match within this (metres) are one
/// prop in two states, of which only one is kept.
const ALT_STATE_TOLERANCE: f64 = 0.3;

/// Shared texture packs many zone materials also use: GLOBAL_ENV_TEX (environment textures) and GLOBAL_AD_TEX
/// (billboard and poster advertisements).
pub fn global_textures(data_dir: &Path) -> Textures {
    let pak = data_dir.join("PAK");
    let mut out = Textures::new();
    for name in ["GLOBAL_ENV_TEX", "GLOBAL_AD_TEX"] {
        let archive = Archive::load(&pak, name);
        let textures = tx::load_textures(archive.file(".tex").unwrap_or(&[]), archive.data(".tvx"));
        out.extend(textures.into_iter().map(|(k, t)| (k, Arc::new(t))));
    }
    out
}

/// A scene object's decoded meshes, their bounds and the variable creating it (None: created at level start).
struct ObjectMeshes {
    owner: u32,
    meshes: Vec<MeshData>,
    bounds: Bounds,
    var: Option<Var>,
}

/// Master objects' meshes by owner, in scene order.
type Masters = IndexMap<u32, Vec<MeshData>>;

/// Placed props whose masters are in another archive than the zone's (see `street` and `models`).
pub struct Props<'a> {
    pub archive: &'a Archive,
    pub instances: Vec<Instance>,
    /// Never glossy: the signals are blended and have an environment map, as glass does, but are opaque, and their
    /// flat faces would glare white in the sun.
    pub matte: bool,
}

/// One scene (a zone or its LOD shell) on its way to a .glb.
pub struct SceneExport<'a> {
    scv: &'a [u8],
    objects: Vec<SceneObject>,
    materials: HashMap<u32, Material>,
    textures: Textures,
    global_textures: &'a Textures,
    /// World maps (baked lighting atlases).
    world: HashSet<u32>,
    tex_dir: PathBuf,
    /// Materials with vertex alpha below 1 somewhere: their alpha (blends, fades) comes from the vertices.
    vertex_alpha: HashSet<u32>,
    /// Metres per UV unit of UV sets 0-3, from each material's largest mesh (for checking layer recipes).
    uv_density: HashMap<u32, [f64; 4]>,
    g: Gltf,
    /// What each material exported as; None: its meshes are skipped.
    cache: HashMap<u32, Option<MatInfo>>,
    /// World-map slot count per shader; materials lacking a world map keep the slot filled with something else.
    world_slots: HashMap<u32, usize>,
    /// Per shader: is +0x110 a colour (all of its materials in 0-1), does +0x120 hold UV scales (some above 1).
    colour_shaders: HashMap<u32, bool>,
    scale_shaders: HashMap<u32, bool>,
    r: &'static Recipes,
    /// The drone's no-collision materials: foliage where they're cut-outs (see `foliage`).
    no_collision: Tagged<NoCollision>,
    /// Faces removed by hand (`ignored_faces.json`), from the zone's objects and its LOD shell's.
    faces: &'static [Faces],
    /// Makes every material matte (see `Props`).
    matte: bool,
    /// The lightbulbs' glTF material, once one is placed.
    bulb_material: Option<usize>,
}

impl<'a> SceneExport<'a> {
    pub fn new(
        archive: &'a Archive,
        global_textures: &'a Textures,
        tex_dir: &Path,
    ) -> Result<Self, String> {
        let scn = archive.file(".scn").ok_or("no scene")?;
        let zone_tex = tx::load_textures(archive.file(".tex").unwrap_or(&[]), archive.data(".tvx"));
        let materials = scene::materials(scn)?;
        // World maps (baked lighting atlases) are the zone's only textures >= 1024 px, but so are some diffuse
        // atlases (building fronts, skylines). Those are some material's first slot; a world map never is.
        let first: HashSet<u32> = materials
            .values()
            .filter_map(|m| m.textures.first().copied())
            .collect();
        let world: HashSet<u32> = zone_tex
            .iter()
            .filter(|(k, t)| t.w.max(t.h) >= tx::WORLD_SIZE as usize && !first.contains(k))
            .map(|(k, _)| *k)
            .collect();
        let mut textures = global_textures.clone();
        textures.extend(zone_tex.into_iter().map(|(k, t)| (k, Arc::new(t))));
        let mut s = Self {
            scv: archive.data(".scv"),
            objects: scene::objects(scn),
            materials,
            textures,
            global_textures,
            world,
            tex_dir: tex_dir.to_path_buf(),
            vertex_alpha: HashSet::new(),
            uv_density: HashMap::new(),
            g: Gltf::new("THPG-FPV converter"),
            cache: HashMap::new(),
            world_slots: HashMap::new(),
            colour_shaders: HashMap::new(),
            scale_shaders: HashMap::new(),
            r: recipes::get(),
            no_collision: Tagged::load(),
            faces: &[],
            matte: false,
            bulb_material: None,
        };
        s.survey_meshes();
        s.survey_shaders();
        Ok(s)
    }

    /// Fills `vertex_alpha` and `uv_density`.
    fn survey_meshes(&mut self) {
        let mut sizes: HashMap<u32, usize> = HashMap::new();
        for obj in &self.objects {
            for rec in &obj.meshes {
                let (vc, mk) = (scene::vertex_count(rec), scene::mesh_material(rec));
                if vc == 0 {
                    continue;
                }
                if !self.vertex_alpha.contains(&mk) && scene::min_vertex_alpha(rec, self.scv) < 0xF0
                {
                    self.vertex_alpha.insert(mk);
                }
                if vc <= *sizes.get(&mk).unwrap_or(&0) {
                    continue;
                }
                sizes.insert(mk, vc);
                let (p, idx) = scene::decode_positions(rec, self.scv);
                if idx.is_empty() {
                    continue;
                }
                let shader = self.materials.get(&mk).map(|m| m.shader);
                let density = std::array::from_fn(|k| {
                    let input = shader.map_or(k, |s| self.r.mesh_input(s, k));
                    let u = self.input_uv(rec, shader, input);
                    if u.iter().any(|x| x.to_bits() != 0) {
                        metres_per_uv(&p, &u, &idx)
                    } else {
                        0.0
                    }
                });
                self.uv_density.insert(mk, density);
            }
        }
    }

    /// Fills `world_slots`, `colour_shaders` and `scale_shaders`.
    fn survey_shaders(&mut self) {
        for m in self.materials.values() {
            let world = self
                .roles(m)
                .iter()
                .rev()
                .take_while(|&&c| c == b'W')
                .count();
            let slots = self.world_slots.entry(m.shader).or_insert(0);
            *slots = world.max(*slots);
            let colour = m
                .consts
                .get(&0x110)
                .is_some_and(|c| c.iter().all(|x| (0.0..=1.0).contains(x)));
            *self.colour_shaders.entry(m.shader).or_insert(true) &= colour;
            let scales = m
                .consts
                .get(&0x120)
                .is_some_and(|sc| sc[..3].iter().copied().fold(f64::MIN, f64::max) > 1.01);
            *self.scale_shaders.entry(m.shader).or_insert(false) |= scales;
        }
    }

    /// With the zone's hand-picked faces left out.
    pub fn without_faces(mut self, zone: &str) -> Self {
        self.faces = lists::get().faces.get(zone).map_or(&[], Vec::as_slice);
        self
    }

    /// Writes the scene under one root node placed at `center` (default: the centre of its own bounds), with vertices
    /// relative to it, so every mesh shares the zone's origin. `objects`: which objects exist and the placed props
    /// (see `ZoneObjects`); None exports every object, hidden ones too (LOD shells). Gated objects are kept, except
    /// alternate states (see `resolve_alternates`). `props`: placed props from other archives.
    /// Returns (stats, center).
    pub fn export(
        &mut self,
        out_path: &Path,
        center: Option<Vec3>,
        objects: Option<&ZoneObjects>,
        props: Vec<Props>,
    ) -> Result<(Stats, Vec3), String> {
        let mut stats: Stats = [
            "objects",
            "hidden_skipped",
            "unsupported_skipped",
            "triangles",
            "instances",
            "gated",
            "alternates_dropped",
            "removed",
            "faces_removed",
            "moved_vertices",
        ]
        .into_iter()
        .map(|k| (k, 0))
        .collect();
        let (mut decoded, mut masters) = self.decode_objects(objects, &mut stats);
        let losers = resolve_alternates(&mut decoded, objects, &mut stats);
        stats["gated"] = decoded.iter().filter(|o| o.var.is_some()).count();
        self.even_foliage(
            decoded
                .iter_mut()
                .flat_map(|o| &mut o.meshes)
                .chain(masters.values_mut().flatten()),
        );
        let center = center.unwrap_or_else(|| match decoded[..] {
            [] => [0.0; 3],
            _ => centre(bounds(
                decoded.iter().flat_map(|o| [o.bounds.0, o.bounds.1]),
            )),
        });
        let root = self.g.add(
            "nodes",
            json!({"name": "zone", "translation": center, "children": []}),
        );
        self.g.list("scenes")[0]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!(root));
        for o in &decoded {
            let mesh = self.mesh(&o.meshes, center, &mut stats);
            self.add_child(
                root,
                json!({"name": format!("{:08x}", o.owner), "mesh": mesh}),
            );
            stats["objects"] += 1;
        }
        let exists = |i: &Instance| i.var.is_none_or(|v| !losers.contains(&v));
        let instances = objects.map_or(&[][..], |o| &o.instances);
        let instances = instances.iter().filter(|i| exists(i));
        self.place(root, center, instances, &masters, &mut stats);
        for mut props in props {
            props.instances.retain(exists);
            self.props(root, center, &props, objects, &mut stats)?;
        }
        self.g.save(out_path).map_err(io_error(out_path))?;
        stats.insert(
            "materials",
            self.g.j["materials"].as_array().map_or(0, Vec::len),
        );
        stats.insert(
            "textures",
            self.g
                .j
                .get("images")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
        );
        Ok((stats, center))
    }

    /// A node under `root` per placement, all placements of a master sharing its mesh.
    fn place<'i>(
        &mut self,
        root: usize,
        center: Vec3,
        instances: impl IntoIterator<Item = &'i Instance>,
        masters: &Masters,
        stats: &mut Stats,
    ) {
        let mut shared: HashMap<u32, usize> = HashMap::new();
        for (k, i) in instances.into_iter().enumerate() {
            let Some(meshes) = masters.get(&i.master) else {
                continue;
            };
            let mesh = match shared.get(&i.master) {
                Some(&m) => m,
                None => {
                    let m = self.mesh(meshes, [0.0; 3], stats);
                    shared.insert(i.master, m);
                    m
                }
            };
            self.add_child(root, instance_node(i, k, mesh, center));
            stats["instances"] += 1;
        }
    }

    /// Places another archive's props. A scene of their own writes them into this .glb: its material cache is separate,
    /// as archives reuse material names for different textures.
    fn props(
        &mut self,
        root: usize,
        center: Vec3,
        props: &Props,
        objects: Option<&ZoneObjects>,
        stats: &mut Stats,
    ) -> Result<(), String> {
        let mut source = SceneExport::new(props.archive, self.global_textures, &self.tex_dir)?;
        source.matte = props.matte;
        std::mem::swap(&mut self.g, &mut source.g);
        let mut masters = Masters::new();
        for obj in std::mem::take(&mut source.objects) {
            if props.instances.iter().any(|i| i.master == obj.owner) {
                let mut meshes = source.decode_object(&obj, stats);
                apply_moves(objects, obj.owner, &mut meshes, stats);
                if !meshes.is_empty() {
                    masters.insert(obj.owner, meshes);
                }
            }
        }
        source.place(root, center, &props.instances, &masters, stats);
        std::mem::swap(&mut self.g, &mut source.g);
        Ok(())
    }

    /// The exported objects' meshes, and the master objects' (by owner) for the placed props.
    fn decode_objects(
        &mut self,
        objects: Option<&ZoneObjects>,
        stats: &mut Stats,
    ) -> (Vec<ObjectMeshes>, Masters) {
        let placed: HashSet<u32> = objects
            .map(|o| o.instances.iter().map(|i| i.master).collect())
            .unwrap_or_default();
        let mut decoded = Vec::new();
        let mut masters = Masters::new();
        let scene_objects = std::mem::take(&mut self.objects);
        for obj in &scene_objects {
            let owner = obj.owner;
            let is_master = placed.contains(&owner);
            let mut var = None;
            if let Some(o) = objects {
                if o.removed.contains(&owner) && !is_master {
                    stats["removed"] += 1;
                    continue;
                }
                let local = o.level_objects.contains(&owner);
                if is_master && (!obj.created || local) {
                    let mut meshes = self.decode_object(obj, stats);
                    apply_moves(objects, owner, &mut meshes, stats);
                    if !meshes.is_empty() {
                        masters.insert(owner, meshes);
                    }
                    continue;
                }
                if !obj.created {
                    var = o.gated.get(&owner).map(|g| g.0);
                }
                if local || !obj.created && var.is_none() {
                    stats["hidden_skipped"] += 1;
                    continue;
                }
            }
            let mut meshes = self.decode_object(obj, stats);
            // before faces are removed, which renumbers the triangles
            apply_moves(objects, owner, &mut meshes, stats);
            for faces in self.faces.iter().filter(|f| f.object.0 == owner) {
                for m in &mut meshes {
                    stats["faces_removed"] +=
                        m.remove_triangles(faces.material.0, &faces.triangles);
                }
            }
            meshes.retain(|m| !m.is_empty());
            // after the moves, so a bulb follows its lamp
            let bulbs = self.bulbs(&meshes);
            meshes.extend(bulbs);
            if meshes.is_empty() {
                continue;
            }
            decoded.push(ObjectMeshes {
                owner,
                bounds: bounds(
                    meshes
                        .iter()
                        .flat_map(|m| (0..m.p.len() / 3).map(|i| point(&m.p, i))),
                ),
                meshes,
                var,
            });
        }
        self.objects = scene_objects;
        (decoded, masters)
    }

    fn add_child(&mut self, parent: usize, node: Value) {
        let node = self.g.add("nodes", node);
        self.g.list("nodes")[parent]["children"]
            .as_array_mut()
            .unwrap()
            .push(json!(node));
    }
}

/// Moves what `moved_objects.json` lists for this object. A master's offsets are in its own axes and move all its
/// placements.
fn apply_moves(
    objects: Option<&ZoneObjects>,
    owner: u32,
    meshes: &mut [MeshData],
    stats: &mut Stats,
) {
    for mv in objects
        .iter()
        .flat_map(|o| o.moves)
        .filter(|mv| mv.object.0 == owner)
    {
        for m in &mut *meshes {
            stats["moved_vertices"] += m.apply_move(mv);
        }
    }
}

/// The glTF node of a placed prop, named by the placing node (so reports name what `ignored_objects.json` takes); `k`
/// numbers unnamed ones.
fn instance_node(i: &Instance, k: usize, mesh: usize, center: Vec3) -> Value {
    let name = i
        .node
        .map_or(format!("{:08x}_{k}", i.master), |n| format!("{n:08x}"));
    let translation = sub(i.pos, center);
    let mut node =
        json!({"name": name, "mesh": mesh, "translation": translation, "rotation": i.rotation});
    if i.scale != [1.0; 3] {
        node["scale"] = json!(i.scale);
    }
    node
}

fn same_bounds(a: &Bounds, b: &Bounds) -> bool {
    (0..3).all(|k| {
        (a.0[k] - b.0[k]).abs() < ALT_STATE_TOLERANCE
            && (a.1[k] - b.1[k]).abs() < ALT_STATE_TOLERANCE
    })
}

/// Drop alternate states among gated objects. A gated object matching the bounds of one created at start is a
/// replacement for it (dropped); gated objects matching ones of another variable link the two variables, and of
/// each linked group only the variable with the most nodes is kept. Returns the dropped variables.
fn resolve_alternates(
    decoded: &mut Vec<ObjectMeshes>,
    objects: Option<&ZoneObjects>,
    stats: &mut Stats,
) -> HashSet<Var> {
    fn find(parent: &mut IndexMap<Var, Var>, mut v: Var) -> Var {
        loop {
            let p = *parent.entry(v).or_insert(v);
            if p == v {
                return v;
            }
            v = p;
        }
    }
    let mut parent: IndexMap<Var, Var> = IndexMap::new();
    let mut dropped = HashSet::new();
    for o in decoded.iter() {
        let Some(var) = o.var else { continue };
        for other in decoded.iter() {
            if other.var == Some(var) || !same_bounds(&o.bounds, &other.bounds) {
                continue;
            }
            match other.var {
                None => {
                    dropped.insert(o.owner);
                }
                Some(ovar) => {
                    let r = find(&mut parent, ovar);
                    let l = find(&mut parent, var);
                    parent.insert(l, r);
                }
            }
        }
    }
    let mut groups: IndexMap<Var, Vec<Var>> = IndexMap::new();
    let keys: Vec<Var> = parent.keys().copied().collect();
    for v in keys {
        let root = find(&mut parent, v);
        groups.entry(root).or_default().push(v);
    }
    let counts: HashMap<Var, usize> = objects
        .map(|o| o.gated.values().copied().collect())
        .unwrap_or_default();
    let mut losers = HashSet::new();
    for vs in groups.values() {
        let keep = vs
            .iter()
            .min_by_key(|v| (Reverse(counts.get(*v).unwrap_or(&0)), v.to_string()));
        losers.extend(vs.iter().copied().filter(|v| Some(v) != keep));
    }
    let before = decoded.len();
    decoded.retain(|o| !dropped.contains(&o.owner) && o.var.is_none_or(|v| !losers.contains(&v)));
    stats["alternates_dropped"] = before - decoded.len();
    losers
}
