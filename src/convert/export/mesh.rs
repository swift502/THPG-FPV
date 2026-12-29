//! Mesh decoding for export (UV sets per material kind, foliage normals and sway) and the glTF meshes.

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Map, json};

use super::{SceneExport, Stats, material::MeshUvs};
use crate::convert::{
    foliage,
    geometry::{Vec3, cross, length, point, sub},
    gltf::{ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER, FLOAT, Gltf, USHORT, f32_bytes},
    lists::{self, Key, Move},
    normals,
    scene::{self, Decoded, SceneObject},
};

/// A decoded mesh ready for glTF: material, positions, normals, colours, UV sets 0 and 1, triangles, and the raw UV
/// sets 2 and 3 of layered materials (in TANGENT).
pub struct MeshData {
    index: Option<usize>,
    /// the game's material key
    pub(super) key: u32,
    pub p: Vec<f64>,
    nrm: Vec<f32>,
    rebuilt: bool,
    col: Vec<f32>,
    pub(super) t0: Vec<f32>,
    t1: Option<Vec<f32>>,
    pub(super) idx: Vec<u32>,
    tan: Option<Vec<f32>>,
    /// foliage and cloth: how each vertex moves in the breeze, four floats (`sway.wesl`)
    pub(super) sway: Option<Vec<f32>>,
}

impl MeshData {
    fn new(key: u32, d: Decoded) -> Self {
        Self {
            index: None,
            key,
            p: d.pos,
            nrm: d.nrm,
            rebuilt: false,
            col: d.col,
            t0: d.t0,
            t1: d.t1,
            idx: d.tris,
            tan: None,
            sway: None,
        }
    }

    /// Split a vertex when its corners need different normals. Keep all other attributes and triangle order.
    fn set_corner_normals(&mut self, normals: &[[f32; 3]]) {
        let mut used = vec![false; self.p.len() / 3];
        let mut vertices = HashMap::new();
        for (index, &normal) in self.idx.iter_mut().zip(normals) {
            let v = *index as usize;
            *index = *vertices
                .entry((v, normal.map(f32::to_bits)))
                .or_insert_with(|| {
                    if !used[v] {
                        used[v] = true;
                        self.nrm[3 * v..3 * v + 3].copy_from_slice(&normal);
                        return v as u32;
                    }
                    let new = self.p.len() / 3;
                    self.p.extend_from_within(3 * v..3 * v + 3);
                    self.nrm.extend(normal);
                    self.col.extend_from_within(4 * v..4 * v + 4);
                    self.t0.extend_from_within(2 * v..2 * v + 2);
                    if let Some(t1) = &mut self.t1 {
                        t1.extend_from_within(2 * v..2 * v + 2);
                    }
                    if let Some(tan) = &mut self.tan {
                        tan.extend_from_within(4 * v..4 * v + 4);
                    }
                    if let Some(sway) = &mut self.sway {
                        sway.extend_from_within(4 * v..4 * v + 4);
                    }
                    new as u32
                });
        }
        self.rebuilt = true;
    }

    /// A mesh of our own: glTF material `index`, white vertex colours, no UVs.
    pub(super) fn untextured(
        index: usize,
        key: u32,
        p: Vec<f64>,
        nrm: Vec<f32>,
        idx: Vec<u32>,
    ) -> Self {
        let vertices = p.len() / 3;
        let decoded = Decoded {
            pos: p,
            nrm,
            col: vec![1.0; 4 * vertices],
            t0: vec![0.0; 2 * vertices],
            t1: None,
            tris: idx,
        };
        Self {
            index: Some(index),
            ..Self::new(key, decoded)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.idx.is_empty()
    }

    /// Moves what `mv` lists, if the mesh uses its material; returns how many vertices it moved.
    pub fn apply_move(&mut self, mv: &Move) -> usize {
        if mv.material.is_some_and(|k| k.0 != self.key) {
            return 0;
        }
        let whole = mv.triangles.is_none() && mv.vertices.is_none();
        let mut moved = vec![whole; self.p.len() / 3];
        for &t in mv.triangles.iter().flatten() {
            for &v in self.idx.as_chunks::<3>().0.get(t).into_iter().flatten() {
                moved[v as usize] = true;
            }
        }
        for &v in mv.vertices.iter().flatten() {
            if let Some(m) = moved.get_mut(v) {
                *m = true;
            }
        }
        let turn = mv.turn.as_ref().map(|t| {
            let (sin, cos) = t.degrees.to_radians().sin_cos();
            (t.pivot, sin, cos)
        });
        for ((p, n), _) in self
            .p
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(self.nrm.as_chunks_mut::<3>().0)
            .zip(&moved)
            .filter(|(_, m)| **m)
        {
            if let Some(([x, z], sin, cos)) = turn {
                let (dx, dz) = (p[0] - x, p[2] - z);
                p[0] = x + dx * cos + dz * sin;
                p[2] = z - dx * sin + dz * cos;
                let (nx, nz) = (f64::from(n[0]), f64::from(n[2]));
                n[0] = (nx * cos + nz * sin) as f32;
                n[2] = (nz * cos - nx * sin) as f32;
            }
            for k in 0..3 {
                p[k] += mv.offset[k];
            }
        }
        moved.iter().filter(|&&m| m).count()
    }

    /// Removes triangles by index (as the exported primitive numbers them) if the mesh uses material `key`; returns
    /// how many it removed.
    pub fn remove_triangles(&mut self, key: u32, triangles: &[usize]) -> usize {
        if self.key != key {
            return 0;
        }
        let before = self.idx.len();
        self.idx = self
            .idx
            .as_chunks::<3>()
            .0
            .iter()
            .enumerate()
            .filter(|(t, _)| !triangles.contains(t))
            .flat_map(|(_, tri)| *tri)
            .collect();
        (before - self.idx.len()) / 3
    }
}

/// World distance per UV unit of a mesh's UV set (area-weighted).
pub fn metres_per_uv(p: &[f64], uv: &[f32], idx: &[u32]) -> f64 {
    let (mut wa, mut ua) = (0.0, 0.0);
    for &[a, b, c] in idx.as_chunks::<3>().0 {
        let (a, b, c) = (a as usize, b as usize, c as usize);
        let origin = point(p, a);
        wa += length(cross(sub(point(p, b), origin), sub(point(p, c), origin)));
        let u = |i: usize| uv[i] as f64;
        ua += ((u(2 * b) - u(2 * a)) * (u(2 * c + 1) - u(2 * a + 1))
            - (u(2 * c) - u(2 * a)) * (u(2 * b + 1) - u(2 * a + 1)))
        .abs();
    }
    if ua > 0.0 { (wa / ua).sqrt() } else { 1.0 }
}

/// Rebuilds the normals of an object's meshes that `rebuilt_normals.json` lists, together, so they smooth across
/// materials. Foliage keeps its crown normals.
fn rebuild_normals(owner: u32, meshes: &mut [MeshData], is_foliage: &[bool]) {
    let list = &lists::get().normals;
    let whole = list.objects.values().any(|zone| zone.contains(&owner));
    let selected: Vec<_> = meshes
        .iter_mut()
        .zip(is_foliage)
        .filter(|(m, foliage)| {
            !**foliage && (whole || list.parts.contains(&(Key(owner), Key(m.key))))
        })
        .map(|(m, _)| m)
        .collect();
    if selected.is_empty() {
        return;
    }
    let corners = normals::rebuild(selected.iter().map(|m| (m.p.as_slice(), m.idx.as_slice())));
    let mut rest = corners.as_slice();
    for m in selected {
        let (part, tail) = rest.split_at(m.idx.len());
        m.set_corner_normals(part);
        rest = tail;
    }
}

impl SceneExport<'_> {
    /// Vertex UV input In.UVk, the UV set index recipes use. Meshes store only the inputs their shader's vertex
    /// program reads (`uv_inputs`), packed; an input it doesn't read is zero.
    pub(super) fn input_uv(&self, rec: &[u8], shader: Option<u32>, k: usize) -> Vec<f32> {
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

    /// An object's meshes, minus those of skipped materials, with faulty normals repaired; foliage gets its plants'
    /// normals and sway.
    pub(super) fn decode_object(&mut self, obj: &SceneObject, stats: &mut Stats) -> Vec<MeshData> {
        let mut meshes = Vec::new();
        for rec in &obj.meshes {
            if scene::vertex_count(rec) == 0 {
                continue;
            }
            let mk = scene::mesh_material(rec);
            let Some(mat) = self.material(mk) else {
                stats["unsupported_skipped"] += 1;
                continue;
            };
            let mesh = match mat.uvs {
                MeshUvs::Raw => self.raw_uv_mesh(rec, mk),
                MeshUvs::Plain {
                    diffuse_slot,
                    input,
                    scale,
                    world_maps,
                } => self.plain_mesh(rec, mk, diffuse_slot, input, world_maps, scale),
                MeshUvs::Water => self.water_mesh(rec, mk),
            };
            if let Some(mut mesh) = mesh {
                mesh.index = mat.index;
                if let Some(index) = mat.index
                    && self.unlit(mk)
                {
                    let tint = tint_of(&self.g.list("materials")[index]);
                    lift_paint(&mut mesh.col, tint);
                }
                meshes.push(mesh);
            }
        }
        let is_foliage: Vec<bool> = meshes
            .iter()
            .map(|m| m.index.is_some_and(|i| self.foliage(i)))
            .collect();
        rebuild_normals(obj.owner, &mut meshes, &is_foliage);
        if is_foliage.contains(&true) {
            let mut parts: Vec<foliage::Part> = meshes
                .iter_mut()
                .zip(&is_foliage)
                .filter(|(_, f)| **f)
                .map(|(m, _)| foliage::Part {
                    pos: &m.p,
                    tris: &m.idx,
                    nrm: &mut m.nrm,
                    sway: m.sway.insert(vec![0.0; 4 * m.p.len() / 3]),
                })
                .collect();
            foliage::crown_normals(&mut parts);
        }
        meshes
    }

    /// A layered material's mesh: the recipe's UV sets In.UV0-3 as stored, 2 and 3 packed in TANGENT.
    fn raw_uv_mesh(&self, rec: &[u8], mk: u32) -> Option<MeshData> {
        let d = scene::decode_mesh(rec, self.scv, 0, None);
        if d.tris.is_empty() {
            return None;
        }
        let shader = self.materials[&mk].shader;
        let [t0, t1, t2, t3] =
            std::array::from_fn(|k| self.input_uv(rec, Some(shader), self.r.mesh_input(shader, k)));
        let tan = (0..scene::vertex_count(rec))
            .flat_map(|v| [t2[2 * v], t2[2 * v + 1], t3[2 * v], t3[2 * v + 1]])
            .collect();
        Some(MeshData {
            t0,
            t1: Some(t1),
            tan: Some(tan),
            ..MeshData::new(mk, d)
        })
    }

    /// A water material's mesh: In.UV0 (the normal maps') and In.UV1 (the flow map's) as stored.
    fn water_mesh(&self, rec: &[u8], mk: u32) -> Option<MeshData> {
        let d = scene::decode_mesh(rec, self.scv, 0, None);
        if d.tris.is_empty() {
            return None;
        }
        let shader = self.materials[&mk].shader;
        Some(MeshData {
            t0: self.input_uv(rec, Some(shader), 0),
            t1: Some(self.input_uv(rec, Some(shader), 1)),
            ..MeshData::new(mk, d)
        })
    }

    /// A plain material's mesh: UV 0 from the diffuse's set (or recipe input `input`), scaled by `scale`, and UV 1
    /// from the first of the `world_maps` last sets.
    fn plain_mesh(
        &self,
        rec: &[u8],
        mk: u32,
        diffuse_slot: usize,
        input: Option<usize>,
        world_maps: Option<usize>,
        scale: f64,
    ) -> Option<MeshData> {
        let nuv = scene::uv_set_count(rec);
        let second = world_maps.filter(|&w| w > 0 && nuv >= w).map(|w| nuv - w);
        // meshes with a UV set per texture slot give each slot its own; the diffuse then isn't always on set 0
        let first = if diffuse_slot != 0 && nuv == self.materials[&mk].textures.len() {
            diffuse_slot
        } else {
            0
        };
        let mut d = scene::decode_mesh(rec, self.scv, first, second);
        if d.tris.is_empty() {
            return None;
        }
        let shader = self.materials.get(&mk).map(|m| m.shader);
        if shader.is_some_and(|s| lists::get().shaders.paint.contains(&s)) {
            // car paint doesn't multiply by the vertex colours (rainbow data)
            d.col.fill(1.0);
        }
        if let (Some(k), Some(s)) = (input, shader) {
            d.t0 = self.input_uv(rec, shader, self.r.mesh_input(s, k));
        }
        if scale != 1.0 {
            for x in &mut d.t0 {
                *x = (f64::from(*x) * scale) as f32;
            }
        }
        Some(MeshData::new(mk, d))
    }

    /// Whether the game draws a material without lighting.
    pub(super) fn unlit(&self, key: u32) -> bool {
        let m = self.materials.get(&key);
        m.is_some_and(|m| lists::get().shaders.unlit.contains(&m.shader))
    }

    /// Whether glTF material `i` is foliage (a no-collision cut-out); marks it so (extras `foliage`) for the app.
    fn foliage(&mut self, i: usize) -> bool {
        let m = &mut self.g.list("materials")[i];
        let yes = m["alphaMode"] == "MASK"
            && m["name"]
                .as_str()
                .is_some_and(|n| self.no_collision.contains(n));
        if yes {
            m["extras"]["foliage"] = json!(true);
        }
        yes
    }

    /// Evens out the brightness of foliage on unlit shaders. [`lift_paint`] doesn't see the texture, which left pale
    /// grass far brighter than dark bushes. Each material's vertex colours are scaled, so hue and variation within it
    /// stay, to bring its mean linear luminance (diffuse × tint × vertex colour) towards `BRIGHTNESS`; `STRENGTH`: how
    /// much of the way, as a ratio (0 none, 1 all).
    pub(super) fn even_foliage<'m>(&mut self, meshes: impl Iterator<Item = &'m mut MeshData>) {
        const BRIGHTNESS: f64 = 0.04;
        const STRENGTH: f64 = 0.75;
        let mut by_material: IndexMap<(u32, usize), Vec<&mut MeshData>> = IndexMap::new();
        for m in meshes {
            if let Some(index) = m.index
                && self.unlit(m.key)
                && self.foliage(index)
            {
                by_material.entry((m.key, index)).or_default().push(m);
            }
        }
        for ((key, index), mut meshes) in by_material {
            let m = &self.materials[&key];
            let Some(base) = self.base_slot(m, &self.roles(m)) else {
                continue;
            };
            let diffuse = self.textures[&m.textures[base]].cutout_colour();
            let tint = tint_of(&self.g.list("materials")[index]);
            let (mut sum, mut count) = ([0.0; 3], 0);
            for c in meshes.iter().flat_map(|m| m.col.as_chunks::<4>().0) {
                for (s, &v) in sum.iter_mut().zip(c) {
                    *s += f64::from(v);
                }
                count += 1;
            }
            let total = luminance(std::array::from_fn(|k| diffuse[k] * tint[k] * sum[k]));
            if total <= 0.0 {
                continue;
            }
            let gain = (BRIGHTNESS * f64::from(count) / total).powf(STRENGTH) as f32;
            for c in meshes.iter_mut().flat_map(|m| m.col.as_chunks_mut::<4>().0) {
                for v in &mut c[..3] {
                    *v *= gain;
                }
            }
        }
    }

    /// glTF mesh of decoded meshes, positions relative to `origin`.
    pub(super) fn mesh(&mut self, meshes: &[MeshData], origin: Vec3, stats: &mut Stats) -> usize {
        let g = &mut self.g;
        let mut prims = Vec::new();
        for m in meshes {
            let vc = m.p.len() / 3;
            let pos = f32_bytes(
                m.p.iter()
                    .enumerate()
                    .map(|(i, v)| (v - origin[i % 3]) as f32),
            );
            let mut attrs = Map::new();
            let position = g.accessor(&pos, FLOAT, vc, "VEC3", ARRAY_BUFFER, 3);
            attrs.insert("POSITION".into(), json!(position));
            attrs.insert("NORMAL".into(), json!(attribute(g, &m.nrm, vc, "VEC3")));
            attrs.insert("COLOR_0".into(), json!(attribute(g, &m.col, vc, "VEC4")));
            let t0 = attribute(g, &m.t0, vc, "VEC2");
            attrs.insert("TEXCOORD_0".into(), json!(t0));
            if let Some(t1) = &m.t1 {
                attrs.insert("TEXCOORD_1".into(), json!(attribute(g, t1, vc, "VEC2")));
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
                attrs.insert("TANGENT".into(), json!(attribute(g, tan, vc, "VEC4")));
            }
            let cloth = super::cloth::sway(m);
            if let Some(sway) = cloth.as_ref().or(m.sway.as_ref()) {
                attrs.insert("_SWAY".into(), json!(attribute(g, sway, vc, "VEC4")));
            }
            let idx: Vec<u8> = m
                .idx
                .iter()
                .flat_map(|&i| u16::try_from(i).expect("glTF vertex index").to_le_bytes())
                .collect();
            let indices = g.accessor(&idx, USHORT, m.idx.len(), "SCALAR", ELEMENT_ARRAY_BUFFER, 0);
            let mut prim = json!({"attributes": attrs, "indices": indices});
            if let Some(i) = m.index {
                prim["material"] = json!(i);
            }
            if m.rebuilt {
                prim["extras"] = json!({"rebuilt_normals": true});
            }
            prims.push(prim);
            stats["triangles"] += m.idx.len() / 3;
        }
        g.add("meshes", json!({"primitives": prims}))
    }
}

/// The accessor of a float vertex attribute of `count` vertices; `ty`: its glTF type (VEC2, ...).
fn attribute(g: &mut Gltf, v: &[f32], count: usize, ty: &str) -> usize {
    g.accessor(
        &f32_bytes(v.iter().copied()),
        FLOAT,
        count,
        ty,
        ARRAY_BUFFER,
        0,
    )
}

/// Luminance of a linear colour.
fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// A plain or layered material's base tint.
fn tint_of(material: &serde_json::Value) -> [f64; 3] {
    let tint = material
        .pointer("/extras/thpg_layers/base/tint")
        .or_else(|| material.pointer("/pbrMetallicRoughness/baseColorFactor"));
    std::array::from_fn(|k| tint.and_then(|t| t[k].as_f64()).unwrap_or(1.0))
}

/// Unlit shaders' vertex colours are painted shading too, which we'd apply on top of our lighting. Where tint times
/// vertex colour is darker than `PAINT_FLOOR` (linear luminance), the vertex colour is brightened up to it, at most
/// `PAINT_LIFT` times. Taken together, so hues stay: some tints and vertex colours cancel out.
fn lift_paint(colours: &mut [f32], tint: [f64; 3]) {
    const PAINT_FLOOR: f64 = 0.5;
    const PAINT_LIFT: f64 = 4.6;
    for c in colours.as_chunks_mut::<4>().0 {
        let painted = luminance(std::array::from_fn(|k| tint[k] * f64::from(c[k])));
        let lift = (PAINT_FLOOR / painted.max(1e-6)).clamp(1.0, PAINT_LIFT);
        for v in &mut c[..3] {
            *v *= lift as f32;
        }
    }
}
