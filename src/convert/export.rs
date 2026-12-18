//! Zone -> glTF export. See AGENTS.md "Conversion" for the material rules.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::{
    foliage,
    gltf::{ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER, FLOAT, Gltf, USHORT, f32_bytes},
    pak::{first_of, qbkey},
    recipes::{self, Alpha, Fetch, Recipe, Recipes},
    round,
    rules::{Instance, Var},
    scene::{self, BLEND_ADDITIVE, BLEND_ALPHA, Material, SceneObject, TWO_SIDED_FLAG},
    textures::{self as tx, Texture},
};

pub type Textures = HashMap<u32, Arc<Texture>>;

/// Cut-out shaders whose mask layer samples its own, differently tiled UV set. A glTF material has one base colour
/// texture, so the mask can't be baked in; these (ground leaf overlays) are skipped. AGENTS.md "Conversion".
const TWO_UV_MASK_SHADERS: [u32; 1] = [0xE06B5BF4];
/// Cut-out shaders have a diffuse, maybe a detail layer, and the mask: at most this many real layers.
const MASK_SHADER_LAYERS: usize = 3;
/// A layer recipe whose base would be this many times blurrier on its UV set than on UV 0 is rejected.
const BLURRY: f64 = 4.0;
/// UV sets this coarse (metres per UV unit) are world-map coordinates (zone-wide atlases: 190-860 m), not a layer's.
const WORLD_UV_METRES: f64 = 150.0;
/// Alpha-blended materials keep blending with an alpha test up to this reference (it only drops fully clear
/// pixels); a hard cut-out would make their soft edges (decals, stains) solid. Such materials write depth, as in the
/// game (glTF extras `depth_write`), so self-overlapping meshes (building shells) don't draw out of order.
const BLEND_TEST_MAX: u32 = 8;
/// Alternate states: objects (from different creation variables) whose bounds match within this (metres) are one
/// prop in two states, of which only one is kept.
const ALT_STATE_TOLERANCE: f64 = 0.3;
/// Water normal maps repeat about this often (metres), whatever the mesh's UVs.
const WATER_TILE_METRES: f64 = 4.0;
/// Linear RGBA of water surfaces: a dark green-blue, slightly see-through; the look comes from reflections.
const WATER_COLOUR: [f64; 4] = [0.02, 0.045, 0.05, 0.9];
/// Shaders whose meshes are left out: puddle overlays (only normal, environment and reflection maps; drawn as opaque
/// cloud reflections, see AGENTS.md "Skipped meshes").
const SKIPPED_SHADERS: [u32; 1] = [0x7B278EF6];
/// Textures whose cards are left out (`skipped_texture`): the soft light glow cards (45e6a153), drawn additively
/// on the WP bridge's lights and alpha-blended on its floating lights, a flare card (662820b7) and the museum
/// tunnels' light shaft cards (2c794494).
const SKIPPED_TEXTURES: [u32; 3] = [0x45E6A153, 0x662820B7, 0x2C794494];
/// Bases drawn opaque although the game blends them by their alpha, which is a reflection amount over a mirror image
/// the app doesn't draw: the Air and Space Museum's marble floor (723eb278).
const OPAQUE_TEXTURES: [u32; 1] = [0x723EB278];
/// Car paint (Pass0 is the paint colour, the tint, with reflections; Pass1Diffuse lays decals, lights and tyres over
/// it by its alpha). Exported opaque, the paint baked under the decals.
const PAINT_SHADERS: [u32; 1] = [0xC03A5953];
/// Additive shaders drawn as glows (`glow_*` materials, unlit and additive in the app): single-texture light panels
/// such as ceiling lamps. Other additive shaders (light shafts, cones, flares) stay skipped.
const GLOW_SHADERS: [u32; 1] = [0x295D9C09];
/// Glazing shaders: alpha is base alpha ? (fresnel + 1 - the environment reflection's mask), so frames, where the
/// mask is 0, come out opaque (the Washington Park bridge dome, the Love Park grates, the Slums glass shells).
/// Other shaders' reflection masks are specular masks.
const GLAZE_SHADERS: [u32; 2] = [0xF4E6DB51, 0x6C12D228];
/// Glazing shaders whose colour layers also add their weight to alpha: the Slums glass shells, a brick wall
/// (Pass1) over glass.
const SOLID_LAYER_SHADERS: [u32; 1] = [0x6C12D228];

/// Statistics of one scene export, in print order.
pub type Stats = IndexMap<&'static str, usize>;

/// A gamma-space colour factor (the game's shaders multiply textures, tints and vertex colours as stored) as the
/// linear factor that gives the same result on linear colours; above 1 (overbright tints) by the 2.2 power.
fn srgb_to_linear(x: f64) -> f64 {
    if x <= 0.0 {
        0.0
    } else if x > 1.0 {
        x.powf(2.2)
    } else if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// World distance per UV unit of a mesh's UV set (area-weighted).
fn metres_per_uv(p: &[f64], uv: &[f32], idx: &[u32]) -> f64 {
    let (mut wa, mut ua) = (0.0, 0.0);
    for t in idx.chunks_exact(3) {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        let e1: [f64; 3] = std::array::from_fn(|i| p[3 * b + i] - p[3 * a + i]);
        let e2: [f64; 3] = std::array::from_fn(|i| p[3 * c + i] - p[3 * a + i]);
        let cx = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        wa += (cx[0] * cx[0] + cx[1] * cx[1] + cx[2] * cx[2]).sqrt();
        let u = |i: usize| uv[i] as f64;
        ua += ((u(2 * b) - u(2 * a)) * (u(2 * c + 1) - u(2 * a + 1))
            - (u(2 * c) - u(2 * a)) * (u(2 * b + 1) - u(2 * a + 1)))
        .abs();
    }
    if ua > 0.0 { (wa / ua).sqrt() } else { 1.0 }
}

/// Shared texture packs many zone materials also use: GLOBAL_ENV_TEX (environment textures) and GLOBAL_AD_TEX
/// (billboard and poster advertisements).
pub fn global_textures(data_dir: &Path) -> Textures {
    let mut out = Textures::new();
    for name in ["GLOBAL_ENV_TEX", "GLOBAL_AD_TEX"] {
        let pak = data_dir.join("PAK");
        let files = super::pak::pak_files(&pak.join(format!("{name}.PAK.PS3")));
        let vram = super::pak::pak_files(&pak.join(format!("{name}_VRAM.PAK.PS3")));
        let tex = files.get(&qbkey(".tex")).map(Vec::as_slice).unwrap_or(&[]);
        let tvx = first_of(&[(&vram, qbkey(".tvx")), (&files, qbkey(".tvx"))]);
        out.extend(
            tx::load_textures(tex, tvx)
                .into_iter()
                .map(|(k, t)| (k, Arc::new(t))),
        );
    }
    out
}

/// What a material exports as: glTF material index (None: no material), world-map slot count, UV0 scale, water.
#[derive(Clone, Copy)]
struct MatInfo {
    index: Option<usize>,
    world_count: Option<usize>,
    scale: f64,
    water: bool,
}

impl MatInfo {
    fn plain(index: Option<usize>) -> Self {
        Self {
            index,
            world_count: None,
            scale: 1.0,
            water: false,
        }
    }
}

/// A decoded mesh ready for glTF: material, positions, normals, colours, UV sets 0 and 1, triangles, and the raw UV
/// sets 2 and 3 of layered materials (in TANGENT).
struct MeshData {
    index: Option<usize>,
    p: Vec<f64>,
    nrm: Vec<f32>,
    col: Vec<f32>,
    t0: Vec<f32>,
    t1: Option<Vec<f32>>,
    idx: Vec<u32>,
    tan: Option<Vec<f32>>,
}

type Bounds = ([f64; 3], [f64; 3]);

pub struct SceneExport<'a> {
    scv: &'a [u8],
    objects: Vec<SceneObject>,
    materials: HashMap<u32, Material>,
    textures: Textures,
    world: HashSet<u32>,
    tex_dir: PathBuf,
    /// Materials with vertex alpha below 1 somewhere: their alpha (blends, fades) comes from the vertices.
    vertex_alpha: HashSet<u32>,
    /// Metres per UV unit of UV sets 0-3, from each material's largest mesh (for checking layer recipes).
    uv_density: HashMap<u32, [f64; 4]>,
    g: Gltf,
    cache: HashMap<u32, Option<MatInfo>>,
    diffuse_slot: HashMap<u32, usize>,
    /// Materials exported with a layer recipe: their meshes carry raw UV sets 0-3.
    layered: HashSet<u32>,
    /// World-map slot count per shader; materials lacking a world map keep the slot filled with something else.
    world_slots: HashMap<u32, usize>,
    /// Per shader: is +0x110 a colour (all of its materials in 0-1), does +0x120 hold UV scales (some above 1).
    colour_shaders: HashMap<u32, bool>,
    scale_shaders: HashMap<u32, bool>,
    r: &'static Recipes,
    /// The drone's no-collision materials: foliage where they're cut-outs (see `foliage`).
    no_collision: HashSet<String>,
}

impl<'a> SceneExport<'a> {
    pub fn new(
        files: &'a HashMap<u32, Vec<u8>>,
        vram: &'a HashMap<u32, Vec<u8>>,
        global_tex: &Textures,
        tex_dir: &Path,
    ) -> Result<Self, String> {
        let scn = files.get(&qbkey(".scn")).ok_or("no scene")?;
        let scv = first_of(&[(vram, qbkey(".scv")), (files, qbkey(".scv"))]);
        let zone_tex = tx::load_textures(
            files.get(&qbkey(".tex")).map(Vec::as_slice).unwrap_or(&[]),
            first_of(&[(vram, qbkey(".tvx")), (files, qbkey(".tvx"))]),
        );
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
        let mut textures = global_tex.clone();
        textures.extend(zone_tex.into_iter().map(|(k, t)| (k, Arc::new(t))));
        let mut s = Self {
            scv,
            objects: scene::objects(scn),
            materials,
            textures,
            world,
            tex_dir: tex_dir.to_path_buf(),
            vertex_alpha: HashSet::new(),
            uv_density: HashMap::new(),
            g: Gltf::new("THPG-FPV converter"),
            cache: HashMap::new(),
            diffuse_slot: HashMap::new(),
            layered: HashSet::new(),
            world_slots: HashMap::new(),
            colour_shaders: HashMap::new(),
            scale_shaders: HashMap::new(),
            r: recipes::get(),
            no_collision: foliage::no_collision(),
        };
        let mut sizes: HashMap<u32, usize> = HashMap::new();
        for obj in &s.objects {
            for rec in &obj.meshes {
                let (vc, mk) = (scene::vertex_count(rec), scene::mesh_material(rec));
                if vc == 0 {
                    continue;
                }
                if !s.vertex_alpha.contains(&mk) && scene::min_vertex_alpha(rec, scv) < 0xF0 {
                    s.vertex_alpha.insert(mk);
                }
                if vc > *sizes.get(&mk).unwrap_or(&0) {
                    sizes.insert(mk, vc);
                    let (p, idx) = scene::decode_positions(rec, scv);
                    if !idx.is_empty() {
                        let shader = s.materials.get(&mk).map(|m| m.shader);
                        let d = std::array::from_fn(|k| {
                            let u = s.input_uv(rec, shader, k);
                            if u.iter().any(|x| x.to_bits() != 0) {
                                metres_per_uv(&p, &u, &idx)
                            } else {
                                0.0
                            }
                        });
                        s.uv_density.insert(mk, d);
                    }
                }
            }
        }
        let mut world_slots = HashMap::new();
        let mut colour = HashMap::new();
        let mut scale = HashMap::new();
        for m in s.materials.values() {
            let r = s.roles(m);
            let n = r.iter().rev().take_while(|&&c| c == b'W').count();
            let e = world_slots.entry(m.shader).or_insert(0);
            *e = n.max(*e);
            let (c, sc) = (m.consts.get(&0x110), m.consts.get(&0x120));
            let prev = *colour.get(&m.shader).unwrap_or(&true);
            colour.insert(
                m.shader,
                prev && c.is_some_and(|c| c.iter().all(|x| (0.0..=1.0).contains(x))),
            );
            let prev = *scale.get(&m.shader).unwrap_or(&false);
            scale.insert(
                m.shader,
                prev || sc
                    .is_some_and(|sc| sc[..3].iter().copied().fold(f64::MIN, f64::max) > 1.01),
            );
        }
        (s.world_slots, s.colour_shaders, s.scale_shaders) = (world_slots, colour, scale);
        Ok(s)
    }

    fn tex(&self, k: u32) -> Option<Arc<Texture>> {
        self.textures.get(&k).cloned()
    }

    fn roles(&self, m: &Material) -> Vec<u8> {
        scene::slot_roles(&m.textures, &self.textures, &self.world)
    }

    fn names(&self, shader: u32) -> Option<&'static Vec<String>> {
        self.r.samplers.get(&shader)
    }

    /// Layer slots holding real textures (placeholders don't count).
    fn layer_count(&self, m: &Material, roles: &[u8]) -> usize {
        m.textures
            .iter()
            .zip(roles)
            .filter(|(k, r)| **r == b'L' && self.textures.get(k).is_some_and(|t| !t.placeholder()))
            .count()
    }

    /// The diffuse slot, or None without layers: the first layer read with a Diffuse sampler (`samplers`), even a
    /// flat placeholder (the surface is then a flat tint: metal, glass, cloth). For shaders the material library
    /// doesn't describe: the first slot when it is a layer, else the first real layer.
    fn base_slot(&self, m: &Material, roles: &[u8]) -> Option<usize> {
        let layers: Vec<usize> = (0..roles.len())
            .filter(|&i| roles[i] == b'L' && self.textures.contains_key(&m.textures[i]))
            .collect();
        if layers.is_empty() {
            return None;
        }
        if let Some(names) = self.names(m.shader).filter(|n| !n.is_empty())
            && let Some(&d) = layers
                .iter()
                .find(|&&i| names.get(i).is_some_and(|n| n.contains("Diffuse")))
        {
            return Some(d);
        }
        if roles[0] == b'L' && layers[0] == 0 {
            return Some(0);
        }
        let real: Vec<usize> = layers
            .iter()
            .copied()
            .filter(|&i| !self.textures[&m.textures[i]].placeholder())
            .collect();
        Some(*real.first().unwrap_or(&layers[0]))
    }

    /// The material's RGBA tint: at the address the shader's recipe reads the base tint from, else +0x110 for shaders
    /// where it is one (colour components in 0-1 in all of the shader's materials). None otherwise, and for an alpha
    /// of 0 (water and some effect shaders keep other values there).
    fn tint(&self, m: &Material) -> Option<[f64; 4]> {
        let known = self
            .r
            .recipes
            .get(&m.shader)
            .and_then(|r| r.base.tint)
            .and_then(|t| t.colour());
        let v = m.consts.get(&known.unwrap_or(0x110))?;
        if !(known.is_some() || *self.colour_shaders.get(&m.shader).unwrap_or(&false))
            || v[3] <= 0.0
        {
            return None;
        }
        Some(*v)
    }

    /// The UV scale of the diffuse in `slot`: the one its shader's recipe reads it with (base, layer or mask), else
    /// +0x120 x for shaders that keep layer scales there (shaders where some material has a component above 1, which
    /// a colour never has). 1 otherwise.
    fn uv_scale(&self, m: &Material, slot: usize) -> f64 {
        if let Some(recipe) = self.r.recipes.get(&m.shader) {
            let mut uses: Vec<Option<&Fetch>> =
                vec![Some(&recipe.base), recipe.alpha.mask.as_ref()];
            for l in &recipe.layers {
                uses.push(Some(&l.fetch));
                uses.push(l.alpha.mask.as_ref());
            }
            for u in uses.into_iter().flatten() {
                if u.slot == slot && u.uv.is_some() {
                    let s: f64 = u.scale.iter().map(|r| r.value(m)).product();
                    return if 0.01 < s && s < 1000.0 { s } else { 1.0 };
                }
            }
            return 1.0; // the recipe doesn't read this slot with a scale; +0x120 is something else in this shader
        }
        match m.consts.get(&0x120) {
            Some(v)
                if *self.scale_shaders.get(&m.shader).unwrap_or(&false)
                    && 0.01 < v[0]
                    && v[0] < 1000.0 =>
            {
                v[0]
            }
            _ => 1.0,
        }
    }

    /// Reflects an environment map all over (glass, polished metal). Terrain shaders' WetCube reflects only where
    /// their WetMask paints wet patches: grass, roads and pavements stay matte.
    fn reflective(&self, m: &Material, roles: &[u8]) -> bool {
        let names = self.names(m.shader).filter(|n| !n.is_empty());
        roles.iter().enumerate().any(|(i, &r)| {
            r == b'E' && !names.is_some_and(|n| n.get(i).is_some_and(|s| s == "WetCube"))
        })
    }

    /// glTF texture index of a texture written as a KTX2 file.
    fn image<'c>(
        &mut self,
        t: &Texture,
        suffix: &str,
        kind: tx::Kind,
        rgba: impl FnOnce() -> Cow<'c, [u8]>,
        clamp: u8,
    ) -> usize {
        let uri = self.image_file(t, suffix, kind, rgba);
        self.g.texture(&uri, clamp)
    }

    /// A texture written as a KTX2 file with mipmaps, without a glTF texture: the uri. The layered materials' textures are files of
    /// their own, never glTF textures: Bevy's glTF loader loads every glTF texture (sRGB unless a material uses it
    /// as a normal map, with the glTF's sampler), and a path loaded twice keeps the first load's settings.
    fn image_file<'c>(
        &self,
        t: &Texture,
        suffix: &str,
        kind: tx::Kind,
        rgba: impl FnOnce() -> Cow<'c, [u8]>,
    ) -> String {
        let name = format!("{:08x}{suffix}.ktx2", t.key);
        let path = self.tex_dir.join(&name);
        if !path.exists() {
            std::fs::write(&path, tx::ktx2(&rgba(), t.w, t.h, kind)).expect("writing a texture");
        }
        format!("textures/{name}")
    }

    /// Mask layer of a cut-out shader: the last layer before the world-map and env slots. Only simple shaders (up
    /// to MASK_SHADER_LAYERS layers) are cut-outs; in the multi-layer terrain shaders that slot is a blend or puddle
    /// map, and baking it in cut whole roads away.
    fn cutout_mask(&self, m: &Material, roles: &[u8], base: usize) -> Option<Arc<Texture>> {
        if self.layer_count(m, roles) > MASK_SHADER_LAYERS {
            return None;
        }
        let base = base as i64;
        let mut i =
            m.textures.len() as i64 - 1 - *self.world_slots.get(&m.shader).unwrap_or(&0) as i64;
        while i > base && matches!(roles[i as usize], b'W' | b'E') {
            i -= 1;
        }
        if i <= base || roles[i as usize] != b'L' {
            return None;
        }
        self.tex(m.textures[i as usize])
            .filter(|t| t.cutout_mask().is_some())
    }

    /// A card drawn with a `SKIPPED_TEXTURES` texture: its first slot holds one and every other slot one too, or a
    /// world or environment map or a flat placeholder. Materials that only reflect one (2c794494 is also a shared
    /// cube map) are kept.
    fn skipped_texture(&self, m: &Material) -> bool {
        let roles = self.roles(m);
        m.textures
            .first()
            .is_some_and(|t| SKIPPED_TEXTURES.contains(t))
            && m.textures.iter().enumerate().all(|(i, t)| {
                SKIPPED_TEXTURES.contains(t)
                    || matches!(roles.get(i), Some(b'W' | b'E'))
                    || self.tex(*t).is_some_and(|t| t.placeholder())
            })
    }

    fn material(&mut self, key: u32) -> Option<MatInfo> {
        if let Some(c) = self.cache.get(&key) {
            return *c;
        }
        let r = self.material_uncached(key);
        self.cache.insert(key, r);
        r
    }

    fn material_uncached(&mut self, key: u32) -> Option<MatInfo> {
        let Some(m) = self.materials.get(&key).cloned() else {
            return Some(MatInfo::plain(None));
        };
        let additive = m.blend == BLEND_ADDITIVE;
        if additive && !GLOW_SHADERS.contains(&m.shader)
            || SKIPPED_SHADERS.contains(&m.shader)
            || self.skipped_texture(&m)
        {
            return None; // light effects (shafts, cones, flares, glows): glTF has no additive blending; puddles
        }
        if !additive
            && let Some(recipe) = self.r.recipes.get(&m.shader)
            && let Some(layered) = self.layered_material(key, &m, recipe)
        {
            return Some(layered);
        }
        let roles = self.roles(&m);
        let name = if additive {
            format!("glow_{key:08x}")
        } else {
            format!("{key:08x}")
        };
        let mut mat = json!({"name": name, "doubleSided": m.flags & TWO_SIDED_FLAG != 0,
            "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.9}});
        let n = roles.iter().position(|&r| r == b'N');
        let normal = n.and_then(|n| self.tex(m.textures[n]));
        if roles.first() == Some(&b'N')
            && let Some(normal) = &normal
            && self.layer_count(&m, &roles) == 0
        {
            // Water: the game's shader draws it from scrolling normal maps and reflections alone, with no diffuse.
            // The app recognises the name and animates the normal map.
            let n = n.unwrap();
            mat["name"] = json!(format!("water_{key:08x}"));
            mat["alphaMode"] = json!("BLEND");
            let index = self.image(
                normal,
                "_n",
                tx::Kind::Normal,
                || Cow::Owned(tx::normal_map(normal)),
                m.address[n],
            );
            mat["normalTexture"] = json!({"index": index});
            mat["pbrMetallicRoughness"] = json!({"baseColorFactor": WATER_COLOUR, "metallicFactor": 0.0, "roughnessFactor": 0.05});
            let index = self.g.add("materials", mat);
            return Some(MatInfo {
                index: Some(index),
                world_count: None,
                scale: 1.0,
                water: true,
            });
        }
        let b = self.base_slot(&m, &roles);
        let base = b.map(|b| self.textures[&m.textures[b]].clone());
        let flat = base.as_ref().is_some_and(|t| t.placeholder());
        let tint = self.tint(&m).unwrap_or([1.0; 4]);
        let paint = PAINT_SHADERS.contains(&m.shader) && base.is_some() && !flat;
        // the game multiplies in gamma space; glTF factors are linear, 0-1
        let mean = base.as_ref().filter(|_| flat).map(|t| t.mean());
        let colour: [f64; 3] = if paint {
            [1.0; 3]
        } else {
            std::array::from_fn(|c| srgb_to_linear(tint[c] * mean.map_or(1.0, |m| m[c])).min(1.0))
        };
        let alpha = if m.blend == BLEND_ALPHA && !paint {
            tint[3]
        } else {
            1.0
        };
        if colour != [1.0; 3] || alpha != 1.0 {
            mat["pbrMetallicRoughness"]["baseColorFactor"] = json!([
                round(colour[0], 4),
                round(colour[1], 4),
                round(colour[2], 4),
                round(alpha, 4)
            ]);
        }
        let mut alpha_test = m.alpha_test;
        let mut mask = None;
        // the shader's recipe reads alpha from the diffuse itself: an opaque diffuse makes the surface opaque, and the
        // last layer slot (a detail map here) isn't a cut-out
        let opaque = paint
            || b.is_some_and(|b| {
                self.r.recipes.get(&m.shader).is_some_and(|r| {
                    r.alpha.mask.as_ref().is_some_and(|am| am.slot == b)
                        && !(r.alpha.vc && self.vertex_alpha.contains(&key))
                })
            }) && base.as_ref().is_some_and(|t| !flat && !t.has_alpha())
                && alpha == 1.0;
        if opaque {
            alpha_test = 0;
        }
        if let (Some(base), Some(b), false) = (&base, b, flat) {
            if (alpha_test != 0 || m.blend == BLEND_ALPHA) && !base.has_alpha() && !opaque {
                mask = self.cutout_mask(&m, &roles, b);
                if mask.is_some() && TWO_UV_MASK_SHADERS.contains(&m.shader) {
                    return None;
                }
                if mask.is_none() && self.layer_count(&m, &roles) > MASK_SHADER_LAYERS {
                    alpha_test = 0; // nothing in the exported material for the test to act on
                }
            }
            let index = if paint {
                let suffix = format!("_p{key:08x}");
                self.image(
                    base,
                    &suffix,
                    tx::Kind::Colour,
                    || Cow::Owned(tx::painted(base, tint)),
                    m.address[b],
                )
            } else if let Some(mask) = &mask {
                let suffix = format!("_m{:08x}", mask.key);
                self.image(
                    base,
                    &suffix,
                    tx::Kind::Colour,
                    || Cow::Owned(tx::masked(base, mask.cutout_mask().unwrap())),
                    m.address[b],
                )
            } else {
                self.image(
                    base,
                    "",
                    tx::Kind::Colour,
                    || Cow::Owned(base.rgba().to_vec()),
                    m.address[b],
                )
            };
            mat["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": index});
        }
        if let (Some(normal), Some(n)) = (&normal, n) {
            let index = self.image(
                normal,
                "_n",
                tx::Kind::Normal,
                || Cow::Owned(tx::normal_map(normal)),
                m.address[n],
            );
            mat["normalTexture"] = json!({"index": index});
        }
        if flat && self.reflective(&m, &roles) {
            // a flat tint with an environment map: glass, polished metal; reflections carry the look
            mat["pbrMetallicRoughness"]["metallicFactor"] = json!(0.8);
            mat["pbrMetallicRoughness"]["roughnessFactor"] = json!(0.08);
        }
        let world_slots: Vec<usize> = (0..roles.len()).filter(|&i| roles[i] == b'W').collect();
        let mut count = None;
        if let Some(&w0) = world_slots.first()
            && let Some(lightmap) = self.tex(m.textures[w0])
        {
            // the game's baked lighting; world maps read the last UV sets, in slot order
            count = Some(world_slots.len());
            let index = self.image(
                &lightmap,
                "",
                tx::Kind::Colour,
                || Cow::Owned(lightmap.rgba().to_vec()),
                m.address[w0],
            );
            let r = json!({"index": index, "texCoord": 1});
            if (base.is_none() || flat)
                && self.layer_count(&m, &roles) == 0
                && !roles.contains(&b'E')
            {
                // only placeholders: the surface's shading comes entirely from the world map (cloth, tarps), tinted
                mat["pbrMetallicRoughness"]["baseColorTexture"] = r;
            } else {
                mat["occlusionTexture"] = r;
            }
        }
        if m.blend == BLEND_ALPHA
            && !opaque
            && alpha == 1.0
            && base
                .as_ref()
                .is_some_and(|t| !flat && mask.is_none() && !t.has_alpha())
            && !self.vertex_alpha.contains(&key)
        {
            return None; // a blended decal whose alpha comes from somewhere glTF can't express: it'd be a solid square
        }
        if alpha_test != 0 && !(m.blend == BLEND_ALPHA && alpha_test <= BLEND_TEST_MAX) {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(round(alpha_test as f64 / 255.0, 3));
        } else if !opaque && (m.blend == BLEND_ADDITIVE || m.blend == BLEND_ALPHA) {
            mat["alphaMode"] = json!("BLEND");
            if alpha_test != 0 {
                mat["extras"] = json!({"depth_write": true});
            }
        }
        let base_tex = mat["pbrMetallicRoughness"].get("baseColorTexture");
        let scale = match (base_tex, b) {
            (Some(t), Some(b)) if t.get("texCoord").is_none_or(|c| c.as_u64() == Some(0)) => {
                self.uv_scale(&m, b)
            }
            _ => 1.0,
        };
        // Meshes with a UV set per texture slot give each slot its own; the diffuse then isn't always on set 0.
        self.diffuse_slot
            .insert(key, if !flat { b.unwrap_or(0) } else { 0 });
        let index = self.g.add("materials", mat);
        Some(MatInfo {
            index: Some(index),
            world_count: count,
            scale,
            water: false,
        })
    }

    /// A material composed like the game's shader (`recipes`): glTF extras `thpg_layers` with the base layer, up to 3
    /// lerped layers and the alpha factors, drawn by the app's layered material. None when the recipe doesn't fit
    /// (missing textures), so the plain export applies.
    fn layered_material(&mut self, key: u32, m: &Material, recipe: &Recipe) -> Option<MatInfo> {
        let rf = |r: Option<recipes::Ref>| r.map_or(1.0, |r| r.value(m));
        let tint = |r: Option<recipes::Ref>| -> Value {
            if let Some(addr) = r.and_then(|r| r.colour()) {
                let v = m.consts.get(&addr).copied().unwrap_or([1.0; 4]);
                return json!([
                    round(srgb_to_linear(v[0]), 4),
                    round(srgb_to_linear(v[1]), 4),
                    round(srgb_to_linear(v[2]), 4)
                ]);
            }
            let v = round(srgb_to_linear(rf(r)), 4);
            json!([v, v, v])
        };
        let scale = |refs: &[recipes::Ref]| round(refs.iter().map(|r| r.value(m)).product(), 5);
        // its own file: the app loads layer textures as linear data, apart from the glTF's sRGB textures
        let tex = |s: &Self, slot: Option<usize>| -> Option<String> {
            let slot = slot?;
            let t = s.tex(*m.textures.get(slot)?)?;
            if t.usage == 1 || s.world.contains(&t.key) {
                return None;
            }
            Some(s.image_file(&t, "_l", tx::Kind::Linear, || Cow::Borrowed(t.rgba())))
        };
        let mask = |s: &Self, a: &Alpha| -> Option<Value> {
            let mk = a.mask.as_ref()?;
            let channel = "xyzw".find(mk.ch.as_deref().unwrap_or("x")).unwrap_or(0);
            if mk.uv.is_some_and(|u| u > 3)
                && s.tex(*m.textures.get(mk.slot)?)
                    .is_some_and(|t| t.placeholder() && t.rgba()[channel] >= 232)
            {
                return None; // a white placeholder on a UV set the mesh doesn't carry: no mask
            }
            let uri = tex(s, Some(mk.slot))?;
            Some(
                json!({"tex": uri, "uv": mk.uv, "scale": scale(&mk.scale), "channel": channel,
                        "clamp": m.address[mk.slot]}),
            )
        };

        // Guards: a recipe that doesn't fit this material (a decoding mistake, or a program variant the log never
        // showed) falls back to the plain export, which handles flat tints, glass and normal-map-first shaders.
        let roles = self.roles(m);
        let names = self.names(m.shader).filter(|n| !n.is_empty());
        let b = &recipe.base;
        let base_uv = b.uv.filter(|&u| u <= 3)?;
        if b.slot >= roles.len() || roles[b.slot] != b'L' {
            return None;
        }
        if Some(b.slot) != self.base_slot(m, &roles) {
            return None; // the recipe's base isn't the diffuse: a decoding mistake (e.g. a spec map read as the base)
        }
        let base_t = self.tex(m.textures[b.slot])?;
        let flat = base_t.placeholder();
        let mut decal = false;
        if flat {
            // a flat tint: the plain export handles plain ones (glass, metal, cloth); the layered material takes
            // blended decals shaped by a mask (blob shadows, stains), which the plain export can't cut out, and flat
            // bases with detail layers (painted kerbs, trims, curtains behind window glass)
            if let Some(am) = &recipe.alpha.mask
                && am.slot < m.textures.len()
                && let Some(mt) = self.tex(m.textures[am.slot])
            {
                decal = m.blend == BLEND_ALPHA && !mt.placeholder() && roles[am.slot] == b'L';
            }
        }
        let dens = self.uv_density.get(&key).copied();
        let overlay = m.alpha_test != 0 || m.blend == BLEND_ALPHA;
        // UV 0, or the finest set when the mesh stores no UV 0 (its shader's vertex program doesn't read it)
        if let Some(d) = dens {
            let ref_density = if d[0] > 0.0 {
                d[0]
            } else {
                d.iter()
                    .copied()
                    .filter(|&x| x > 0.0)
                    .fold(f64::INFINITY, f64::min)
            };
            let ref_density = if ref_density.is_finite() {
                ref_density
            } else {
                0.0
            };
            if base_uv != 0 && !overlay && d[base_uv] > BLURRY * ref_density {
                return None; // an opaque base far blurrier on its UV set than the mesh's texture UVs
            }
        }
        let base_tex = tex(self, Some(b.slot))?;
        let opaque = OPAQUE_TEXTURES.contains(&base_t.key);
        let mut alpha = json!({"tex": recipe.alpha.tex && !opaque, "vc": recipe.alpha.vc,
            "value": round(rf(recipe.alpha.constant).min(1.0), 4), "mask": mask(self, &recipe.alpha)});
        if let Some(am) = &recipe.alpha.mask
            && (am.slot >= roles.len() || roles[am.slot] != b'L')
        {
            // the recipe's alpha reads an environment / normal map here: that program variant writes something else
            // to alpha (the log never showed this material's); its cut-out is the base texture's alpha
            alpha = json!({"tex": true, "vc": false, "value": 1.0, "mask": null});
        }
        let base_scale = scale(&b.scale);
        let mut out = json!({"base": {"tex": base_tex, "uv": base_uv, "scale": base_scale, "tint": tint(b.tint),
                                      "clamp": m.address[b.slot]},
                             "alpha": alpha, "layers": []});
        // the normal map: its own fetch (UV set and tiling, often not the diffuse's: m_psPass0Tiling.y,
        // m_psNormalTiling); recipes without one (kept from older logs) use the Pass0Normal slot on the base's
        let rn = recipe.normal.as_ref();
        let n = match rn {
            Some(rn) if rn.slot < roles.len() && roles[rn.slot] == b'N' => Some(rn.slot),
            _ => (0..roles.len())
                .find(|&i| {
                    roles[i] == b'N'
                        && names.is_none_or(|n| n.get(i).is_some_and(|s| s == "Pass0Normal"))
                })
                .or_else(|| roles.iter().position(|&r| r == b'N')),
        };
        if let Some(n) = n
            && let Some(normal) = self.tex(m.textures[n])
            && !normal.placeholder()
        {
            let (nuv, nscale) = match rn {
                Some(rn) if rn.slot == n && rn.uv.is_some_and(|u| u <= 3) => {
                    (rn.uv.unwrap(), scale(&rn.scale))
                }
                _ => (base_uv, base_scale),
            };
            let uri = self.image_file(&normal, "_ln", tx::Kind::Normal, || {
                Cow::Owned(tx::normal_map(&normal))
            });
            out["normal"] = json!({"tex": uri, "uv": nuv, "scale": nscale});
        }
        // a colour layer on UV coordinates as coarse as a world map's (repeating less than every WORLD_UV_METRES) is
        // one flat colour over the mesh: the vertex program feeds that layer other coordinates. Masks on coarse sets
        // are leaf patches, as in the game.
        let dens = dens.unwrap_or([1.0; 4]);
        let mut detail = false; // a layer adding texture detail
        let mut layers = Vec::new();
        for l in &recipe.layers {
            let f = &l.fetch;
            let a = &l.alpha;
            // a glazing shader's environment reflection: no colour here, but its mask marks the glass: the game's
            // alpha is base alpha × (2 - mask), so frames come out opaque
            if GLAZE_SHADERS.contains(&m.shader)
                && f.uv.is_none()
                && roles.get(f.slot) == Some(&b'E')
                && let Some(mk) = &a.mask
                && roles.get(mk.slot) == Some(&b'L')
                && mk.uv.is_some_and(|u| u <= 3)
                && let Some(mv) = mask(self, a)
            {
                layers.push(
                    json!({"tex": mv["tex"], "uv": mv["uv"], "scale": mv["scale"], "glaze": true,
                                   "alpha": {"tex": false, "vc": false, "value": 1.0, "mask": mv}}),
                );
                continue;
            }
            if f.slot >= roles.len() || roles[f.slot] != b'L' {
                continue; // the material fills this layer's slot with something else (a world map): unused
            }
            if let Some(names) = names
                && !names.get(f.slot).is_some_and(|s| s.contains("Diffuse"))
            {
                continue; // a spec or mask map decoded as a colour layer
            }
            if let Some(u) = f.uv
                && u <= 3
                && dens[u] > WORLD_UV_METRES
            {
                continue;
            }
            let t = tex(self, Some(f.slot));
            let weight = a.constant.map_or(1.0, |c| c.value(m));
            let (Some(t), Some(uv)) = (t, f.uv.filter(|&u| u <= 3)) else {
                continue;
            };
            if weight <= 0.0 {
                continue;
            }
            let layer_mask = mask(self, a);
            if layer_mask
                .as_ref()
                .and_then(|v| v["uv"].as_u64())
                .is_some_and(|u| u > 3)
            {
                continue; // masked on a UV set the mesh doesn't carry
            }
            let layer_tex = &self.textures[&m.textures[f.slot]];
            if layer_tex.placeholder() && a.mask.is_none() {
                continue; // an unused layer slot
            }
            detail = detail
                || !layer_tex.placeholder()
                || a.mask.as_ref().is_some_and(|mk| {
                    mk.slot < m.textures.len()
                        && self
                            .textures
                            .get(&m.textures[mk.slot])
                            .is_some_and(|t| !t.placeholder())
                });
            layers.push(json!({"tex": t, "uv": uv, "scale": scale(&f.scale), "tint": tint(f.tint),
                               "clamp": m.address[f.slot], "solid": SOLID_LAYER_SHADERS.contains(&m.shader),
                               "alpha": {"tex": a.tex, "vc": a.vc, "value": round(weight, 4), "mask": layer_mask}}));
        }
        out["layers"] = Value::Array(layers);
        let coarse = |a: &Value| {
            a["mask"]
                .get("uv")
                .and_then(Value::as_u64)
                .is_some_and(|u| u > 3)
        };
        if coarse(&out["alpha"])
            || out["layers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| coarse(&l["alpha"]))
        {
            return None;
        }
        if flat && !decal && !detail {
            return None; // only the flat tint: the plain export draws it
        }
        let mut mat = json!({"name": format!("{key:08x}"), "doubleSided": m.flags & TWO_SIDED_FLAG != 0,
            "extras": {"thpg_layers": out.clone()},
            "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.9}});
        if self.reflective(m, &roles) && (flat || m.blend == BLEND_ALPHA) {
            mat["pbrMetallicRoughness"]["roughnessFactor"] = json!(0.1); // glass: the game reflects its environment map
        }
        // Transparent draws can't batch, so blending is kept only where the recipe can really fade: an alpha below 1
        // or vertex alpha, or soft texture alpha or masks. Hard ones are cut-outs (as in most of the game's blended layers).
        let base_alpha = out["alpha"]["tex"].as_bool().unwrap() && base_t.has_alpha();
        let out_mask = &out["alpha"]["mask"];
        let cutout = base_alpha || !out_mask.is_null();
        // blob shadows and stains fade by their mask's soft edges, not a cut-out of it
        let soft_mask = m.blend == BLEND_ALPHA
            && !out_mask.is_null()
            && self.textures[&m.textures[recipe.alpha.mask.as_ref().unwrap().slot]]
                .soft_alpha(out_mask["channel"].as_u64().unwrap() as usize);
        let fades = out["alpha"]["value"].as_f64().unwrap() < 0.999
            || out["alpha"]["vc"].as_bool().unwrap() && self.vertex_alpha.contains(&key)
            || base_alpha && base_t.soft_alpha(3)
            || soft_mask;
        if m.alpha_test != 0 && !(m.blend == BLEND_ALPHA && m.alpha_test <= BLEND_TEST_MAX) {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(round(m.alpha_test as f64 / 255.0, 3));
        } else if m.blend == BLEND_ALPHA && fades {
            mat["alphaMode"] = json!("BLEND");
            if m.alpha_test != 0 {
                mat["extras"]["depth_write"] = json!(true);
            }
        } else if m.blend == BLEND_ALPHA && cutout {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(0.5);
        }
        self.layered.insert(key);
        Some(MatInfo::plain(Some(self.g.add("materials", mat))))
    }

    /// Vertex UV input In.UVk, the UV set index recipes use. Meshes store only the inputs their shader's vertex
    /// program reads (`uv_inputs`), packed; an input it doesn't read is zero.
    fn input_uv(&self, rec: &[u8], shader: Option<u32>, k: usize) -> Vec<f32> {
        let inputs = shader
            .and_then(|s| self.r.uv_inputs.get(&s))
            .filter(|i| !i.is_empty());
        match inputs {
            Some(inputs) if scene::uv_set_count(rec) == inputs.len() => {
                match inputs.iter().position(|&i| i == k) {
                    Some(i) => scene::uv_set(rec, self.scv, i),
                    None => vec![0.0; 2 * scene::vertex_count(rec)],
                }
            }
            _ => scene::uv_set(rec, self.scv, k),
        }
    }

    /// Write the scene under one root node placed at `center` (default: the centre of its own bounds), with
    /// vertices relative to it, so every mesh shares the zone's origin for distance-based LOD switching.
    /// `instances`: node-array placements of hidden master objects (props modelled around their own origin).
    /// `gated`: object owner -> (creation variable, node count of that variable) of objects not created at level
    /// start but by a script variable (unlocked areas, game progress); they're kept, except alternate states (see
    /// `resolve_alternates`). `removed`: owners left out (breakables). `local`: LevelObject owners, modelled around
    /// their own origin and placed only through `instances`, even when created at level start.
    /// Returns (stats, center, bounds min, bounds max).
    #[allow(clippy::too_many_arguments)]
    pub fn export(
        &mut self,
        out_path: &Path,
        include_hidden: bool,
        center: Option<[f64; 3]>,
        instances: &[Instance],
        gated: &HashMap<u32, (Var, usize)>,
        removed: &HashSet<u32>,
        local: &HashSet<u32>,
    ) -> Result<(Stats, [f64; 3], [f64; 3], [f64; 3]), String> {
        let mut stats: Stats = [
            "objects",
            "hidden_skipped",
            "unsupported_skipped",
            "triangles",
            "instances",
            "gated",
            "alternates_dropped",
            "removed",
        ]
        .into_iter()
        .map(|k| (k, 0))
        .collect();
        let masters: HashSet<u32> = instances.iter().map(|i| i.0).collect();
        let mut decoded: Vec<(u32, Vec<MeshData>, Bounds, Option<Var>)> = Vec::new();
        let mut master_meshes: HashMap<u32, Vec<MeshData>> = HashMap::new();
        let objects = std::mem::take(&mut self.objects);
        for obj in &objects {
            if removed.contains(&obj.owner) && !masters.contains(&obj.owner) {
                stats["removed"] += 1;
                continue;
            }
            let master =
                masters.contains(&obj.owner) && (!obj.created || local.contains(&obj.owner));
            if local.contains(&obj.owner) && !master {
                stats["hidden_skipped"] += 1;
                continue;
            }
            let var = if obj.created || include_hidden || master {
                None
            } else {
                gated.get(&obj.owner).map(|g| g.0)
            };
            if !obj.created && !include_hidden && !master && var.is_none() {
                stats["hidden_skipped"] += 1;
                continue;
            }
            let meshes = self.decode_object(obj, &mut stats);
            if meshes.is_empty() {
                continue;
            }
            if master {
                master_meshes.insert(obj.owner, meshes);
                continue;
            }
            let (mut blo, mut bhi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for m in &meshes {
                for (i, v) in m.p.iter().enumerate() {
                    blo[i % 3] = blo[i % 3].min(*v);
                    bhi[i % 3] = bhi[i % 3].max(*v);
                }
            }
            decoded.push((obj.owner, meshes, (blo, bhi), var));
        }
        self.objects = objects;
        let losers = resolve_alternates(&mut decoded, gated, &mut stats);
        let instances: Vec<&Instance> = instances
            .iter()
            .filter(|i| i.4.is_none_or(|v| !losers.contains(&v)))
            .collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for (_, _, (blo, bhi), var) in &decoded {
            stats["gated"] += var.is_some() as usize;
            for k in 0..3 {
                lo[k] = lo[k].min(blo[k]);
                hi[k] = hi[k].max(bhi[k]);
            }
        }
        if decoded.is_empty() {
            (lo, hi) = ([0.0; 3], [0.0; 3]);
        }
        let center = center.unwrap_or(std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0));
        let root = self.g.add(
            "nodes",
            json!({"name": "zone", "translation": center, "children": []}),
        );
        self.g.j["scenes"][0]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!(root));
        for (owner, meshes, _, _) in &decoded {
            let mesh = self.mesh(meshes, center, &mut stats);
            let node = self.g.add(
                "nodes",
                json!({"name": format!("{owner:08x}"), "mesh": mesh}),
            );
            self.g.j["nodes"][root]["children"]
                .as_array_mut()
                .unwrap()
                .push(json!(node));
            stats["objects"] += 1;
        }
        let mut shared: HashMap<u32, usize> = HashMap::new();
        for (k, &&(master, pos, rot, scale, _, node_name)) in instances.iter().enumerate() {
            let Some(meshes) = master_meshes.get(&master) else {
                continue;
            };
            let mesh = match shared.get(&master) {
                Some(&m) => m,
                None => {
                    let m = self.mesh(meshes, [0.0; 3], &mut stats);
                    shared.insert(master, m);
                    m
                }
            };
            // named by the placing node, so reports name what `removed_by_hand` takes
            let name = node_name.map_or(format!("{master:08x}_{k}"), |n| format!("{n:08x}"));
            let mut node = json!({"name": name, "mesh": mesh,
                "translation": [pos[0] - center[0], pos[1] - center[1], pos[2] - center[2]], "rotation": rot});
            if scale != [1.0; 3] {
                node["scale"] = json!(scale);
            }
            let node = self.g.add("nodes", node);
            self.g.j["nodes"][root]["children"]
                .as_array_mut()
                .unwrap()
                .push(json!(node));
            stats["instances"] += 1;
        }
        self.g
            .save(out_path)
            .map_err(|e| format!("{}: {e}", out_path.display()))?;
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
        Ok((stats, center, lo, hi))
    }

    fn decode_object(&mut self, obj: &SceneObject, stats: &mut Stats) -> Vec<MeshData> {
        let mut meshes = Vec::new();
        let quarter = scene::normal_turn(&obj.meshes, self.scv);
        for rec in &obj.meshes {
            let vc = scene::vertex_count(rec);
            if vc == 0 {
                continue;
            }
            let mk = scene::mesh_material(rec);
            let Some(mat) = self.material(mk) else {
                stats["unsupported_skipped"] += 1;
                continue;
            };
            if self.layered.contains(&mk) {
                let d = scene::decode_mesh(rec, self.scv, None, 0, quarter);
                if d.tris.is_empty() {
                    continue;
                }
                let shader = self.materials[&mk].shader;
                // the recipe's UV sets: In.UV0-3
                let raw: Vec<Vec<f32>> = (0..4)
                    .map(|k| self.input_uv(rec, Some(shader), k))
                    .collect();
                let tan = (0..vc)
                    .flat_map(|v| {
                        [
                            raw[2][2 * v],
                            raw[2][2 * v + 1],
                            raw[3][2 * v],
                            raw[3][2 * v + 1],
                        ]
                    })
                    .collect();
                let mut raw = raw.into_iter();
                meshes.push(MeshData {
                    index: mat.index,
                    p: d.pos,
                    nrm: d.nrm,
                    col: d.col,
                    t0: raw.next().unwrap(),
                    t1: raw.next(),
                    idx: d.tris,
                    tan: Some(tan),
                });
                continue;
            }
            let nuv = scene::uv_set_count(rec);
            let second = mat
                .world_count
                .filter(|&w| w > 0 && nuv >= w)
                .map(|w| nuv - w);
            let slot = *self.diffuse_slot.get(&mk).unwrap_or(&0);
            let first = if slot != 0 && nuv == self.materials[&mk].textures.len() {
                slot
            } else {
                0
            };
            let d = scene::decode_mesh(rec, self.scv, second, first, quarter);
            if d.tris.is_empty() {
                continue;
            }
            let mut d = d;
            if PAINT_SHADERS.contains(&self.materials[&mk].shader) {
                // car paint doesn't multiply by the vertex colours (rainbow data)
                d.col.fill(1.0);
            }
            let mut scale = mat.scale;
            if mat.water {
                scale = metres_per_uv(&d.pos, &d.t0, &d.tris) / WATER_TILE_METRES;
            }
            let t0 = if scale != 1.0 {
                d.t0.iter().map(|&x| (x as f64 * scale) as f32).collect()
            } else {
                d.t0
            };
            meshes.push(MeshData {
                index: mat.index,
                p: d.pos,
                nrm: d.nrm,
                col: d.col,
                t0,
                t1: d.t1,
                idx: d.tris,
                tan: None,
            });
        }
        let is_foliage: Vec<bool> = meshes
            .iter()
            .map(|m| m.index.is_some_and(|i| self.foliage(i)))
            .collect();
        if is_foliage.contains(&true) {
            let mut parts: Vec<foliage::Part> = meshes
                .iter_mut()
                .zip(&is_foliage)
                .filter(|(_, f)| **f)
                .map(|(m, _)| foliage::Part {
                    pos: &m.p,
                    tris: &m.idx,
                    nrm: &mut m.nrm,
                })
                .collect();
            foliage::crown_normals(&mut parts);
        }
        meshes
    }

    /// Whether glTF material `i` is foliage (a no-collision cut-out); marks it so (extras `foliage`) for the app.
    fn foliage(&mut self, i: usize) -> bool {
        let m = &mut self.g.j["materials"][i];
        let yes = m["alphaMode"] == "MASK"
            && m["name"]
                .as_str()
                .is_some_and(|n| self.no_collision.contains(n));
        if yes {
            m["extras"]["foliage"] = json!(true);
        }
        yes
    }

    /// glTF mesh of decoded meshes, positions relative to `origin`.
    fn mesh(&mut self, meshes: &[MeshData], origin: [f64; 3], stats: &mut Stats) -> usize {
        let g = &mut self.g;
        let mut prims = Vec::new();
        for m in meshes {
            let vc = m.p.len() / 3;
            let pos = f32_bytes(
                m.p.iter()
                    .enumerate()
                    .map(|(i, v)| (v - origin[i % 3]) as f32),
            );
            let mut attrs = serde_json::Map::new();
            attrs.insert(
                "POSITION".into(),
                json!(g.accessor(&pos, FLOAT, vc, "VEC3", ARRAY_BUFFER, 3)),
            );
            attrs.insert(
                "NORMAL".into(),
                json!(g.accessor(
                    &f32_bytes(m.nrm.iter().copied()),
                    FLOAT,
                    vc,
                    "VEC3",
                    ARRAY_BUFFER,
                    0
                )),
            );
            attrs.insert(
                "COLOR_0".into(),
                json!(g.accessor(
                    &f32_bytes(m.col.iter().copied()),
                    FLOAT,
                    vc,
                    "VEC4",
                    ARRAY_BUFFER,
                    0
                )),
            );
            let t0 = g.accessor(
                &f32_bytes(m.t0.iter().copied()),
                FLOAT,
                vc,
                "VEC2",
                ARRAY_BUFFER,
                0,
            );
            attrs.insert("TEXCOORD_0".into(), json!(t0));
            if let Some(t1) = &m.t1 {
                attrs.insert(
                    "TEXCOORD_1".into(),
                    json!(g.accessor(
                        &f32_bytes(t1.iter().copied()),
                        FLOAT,
                        vc,
                        "VEC2",
                        ARRAY_BUFFER,
                        0
                    )),
                );
            } else if let Some(i) = m.index {
                let mat = &g.j["materials"][i];
                let uses_uv1 = mat.get("occlusionTexture").is_some()
                    || mat["pbrMetallicRoughness"]
                        .get("baseColorTexture")
                        .and_then(|t| t.get("texCoord"))
                        == Some(&json!(1));
                if uses_uv1 {
                    attrs.insert("TEXCOORD_1".into(), json!(t0));
                }
            }
            if let Some(tan) = &m.tan {
                // UV sets 2 and 3, packed
                attrs.insert(
                    "TANGENT".into(),
                    json!(g.accessor(
                        &f32_bytes(tan.iter().copied()),
                        FLOAT,
                        vc,
                        "VEC4",
                        ARRAY_BUFFER,
                        0
                    )),
                );
            }
            let idx: Vec<u8> = m
                .idx
                .iter()
                .flat_map(|&i| (i as u16).to_le_bytes())
                .collect();
            let indices = g.accessor(&idx, USHORT, m.idx.len(), "SCALAR", ELEMENT_ARRAY_BUFFER, 0);
            let mut prim = json!({"attributes": attrs, "indices": indices});
            if let Some(i) = m.index {
                prim["material"] = json!(i);
            }
            prims.push(prim);
            stats["triangles"] += m.idx.len() / 3;
        }
        g.add("meshes", json!({"primitives": prims}))
    }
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
fn resolve_alternates<M>(
    decoded: &mut Vec<(u32, M, Bounds, Option<Var>)>,
    gated: &HashMap<u32, (Var, usize)>,
    stats: &mut Stats,
) -> HashSet<Var> {
    let mut parent: IndexMap<Var, Var> = IndexMap::new();
    fn find(parent: &mut IndexMap<Var, Var>, mut v: Var) -> Var {
        loop {
            let p = *parent.entry(v).or_insert(v);
            if p == v {
                return v;
            }
            v = p;
        }
    }
    let mut dropped = HashSet::new();
    for (owner, _, bx, var) in decoded.iter() {
        let Some(var) = *var else { continue };
        for (_, _, obx, ovar) in decoded.iter() {
            if *ovar == Some(var) || !same_bounds(bx, obx) {
                continue;
            }
            match *ovar {
                None => {
                    dropped.insert(*owner);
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
    let counts: HashMap<Var, usize> = gated.values().copied().collect();
    let mut losers = HashSet::new();
    for vs in groups.values() {
        // a variable may be a tuple of them
        let rank = |v: &Var| {
            (
                std::cmp::Reverse(*counts.get(v).unwrap_or(&0)),
                v.to_string(),
            )
        };
        let mut keep = vs[0];
        for v in &vs[1..] {
            if rank(v) < rank(&keep) {
                keep = *v;
            }
        }
        losers.extend(vs.iter().copied().filter(|&v| v != keep));
    }
    let before = decoded.len();
    decoded.retain(|(owner, _, _, var)| {
        !dropped.contains(owner) && var.is_none_or(|v| !losers.contains(&v))
    });
    stats["alternates_dropped"] = before - decoded.len();
    losers
}
