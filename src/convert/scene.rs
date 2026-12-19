//! THPG scene files (.scn materials + scene section, .scv vertex/index data).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use super::{
    pak::{be16, be32, bef32},
    srgb_to_linear,
    textures::Texture,
};

const SCENE_MARK: &[u8] = b"\x00\x0f\x00\x90";
const BABEFACE: &[u8] = b"\xba\xbe\xfa\xce";
/// Object flag: exists at level start.
const CREATED: u32 = 0x40000;
/// Triangle strip restart index.
const RESTART: u16 = 0x7FFF;

/// Material flags (+0xCC): drawn two-sided (foliage, cables, light cards).
pub const TWO_SIDED_FLAG: u32 = 0x8;
/// Blend modes (+0xD8).
pub const BLEND_ADDITIVE: u32 = 1;
pub const BLEND_ALPHA: u32 = 3;

/// A material record: +0 key, +0xA0 shader, +0xB8 texture count, +0xBC texture key offset, +0xC4 record size,
/// +0xCC flags, +0xD8 blend, +0xE8 alpha-test word (reference in the top byte), +0xEA one address-mode byte per
/// texture slot (bit 0 clamps U, bit 1 V, bit 2 presumably W; 0 wraps), then the shader constants as f32x4
/// vectors from +0x100 up to the texture keys. Their layout depends on the shader; in most shaders +0x110 is an RGBA
/// tint and +0x120 holds per-layer UV scales, the diffuse's first (see `export`).
#[derive(Clone)]
pub struct Material {
    pub key: u32,
    pub shader: u32,
    pub textures: Vec<u32>,
    pub address: Vec<u8>,
    pub flags: u32,
    pub blend: u32,
    pub alpha_test: u32,
    pub consts: BTreeMap<u32, [f64; 4]>,
}

impl Material {
    fn read(d: &[u8], o: usize) -> Self {
        let toff = be32(d, o + 0xBC) as usize;
        let count = be32(d, o + 0xB8) as usize;
        let textures: Vec<u32> = (0..count).map(|k| be32(d, o + toff + 4 * k)).collect();
        let address = (0..count).map(|k| d[o + 0xEA + k] & 3).collect();
        let mut consts = BTreeMap::new();
        let mut a = 0x100;
        while (a as isize) < toff as isize - 15 {
            consts.insert(
                a as u32,
                std::array::from_fn(|i| bef32(d, o + a + 4 * i) as f64),
            );
            a += 16;
        }
        Self {
            key: be32(d, o),
            shader: be32(d, o + 0xA0),
            textures,
            address,
            flags: be32(d, o + 0xCC),
            blend: be32(d, o + 0xD8),
            alpha_test: be32(d, o + 0xE8) >> 24,
            consts,
        }
    }

    /// Component `c` of the constant at `addr`, 1 when the material has none there.
    pub fn constant(&self, addr: u32, c: usize) -> f64 {
        self.consts.get(&addr).map_or(1.0, |v| v[c])
    }
}

/// Materials by key, from the chain at 0x30 (u16 count at 0x22) up to BABEFACE.
pub fn materials(scn: &[u8]) -> Result<HashMap<u32, Material>, String> {
    let mut o = 0x30;
    let mut out = HashMap::new();
    for _ in 0..be16(scn, 0x22) {
        let m = Material::read(scn, o);
        o += be32(scn, o + 0xC4) as usize;
        out.insert(m.key, m);
    }
    if scn.get(o..o + 4) != Some(BABEFACE) {
        return Err("material chain doesn't end at BABEFACE".into());
    }
    Ok(out)
}

/// Per texture slot: W world map (lightmap atlas), N normal map, E environment map, L layer (diffuse first,
/// then detail / blend / mask layers). Some normal maps aren't marked by their usage byte; they're told by their
/// colours (see `Texture::looks_normal`).
pub fn slot_roles(
    keys: &[u32],
    textures: &HashMap<u32, Arc<Texture>>,
    world: &HashSet<u32>,
) -> Vec<u8> {
    keys.iter()
        .map(|k| {
            let t = textures.get(k);
            if world.contains(k) {
                b'W'
            } else if t.is_some_and(|t| t.usage == 1 || t.looks_normal()) {
                b'N'
            } else if t.is_some_and(|t| t.usage == 4) {
                b'E'
            } else {
                b'L'
            }
        })
        .collect()
}

pub struct SceneObject {
    pub owner: u32,
    pub created: bool,
    /// Mesh records, 0x80 bytes each.
    pub meshes: Vec<Vec<u8>>,
}

/// Scene objects with their mesh records. Offsets in the scene section are -0x30 relative: +0x3C object count,
/// +0x40 objects (0x60: +4 owner node, +8 flags), +0x44 bounds (0x60: +0x48 first mesh, +0x4C mesh count),
/// +0x50 mesh records.
pub fn objects(scn: &[u8]) -> Vec<SceneObject> {
    let bf = memchr::memmem::find(scn, BABEFACE).expect("BABEFACE");
    let sc = &scn[bf + memchr::memmem::find(&scn[bf..], SCENE_MARK).expect("scene section")..];
    let n = be32(sc, 0x3C) as usize;
    let (ob, bt, rb) = (
        be32(sc, 0x40) as usize - 0x30,
        be32(sc, 0x44) as usize - 0x30,
        be32(sc, 0x50) as usize - 0x30,
    );
    (0..n)
        .map(|i| {
            let (first, count) = (
                be32(sc, bt + 0x60 * i + 0x48) as usize,
                be32(sc, bt + 0x60 * i + 0x4C) as usize,
            );
            SceneObject {
                owner: be32(sc, ob + 0x60 * i + 4),
                created: be32(sc, ob + 0x60 * i + 8) & CREATED != 0,
                meshes: (first..first + count)
                    .map(|m| sc[rb + 0x80 * m..rb + 0x80 * m + 0x80].to_vec())
                    .collect(),
            }
        })
        .collect()
}

pub fn mesh_material(rec: &[u8]) -> u32 {
    be32(rec, 0x14)
}

pub fn vertex_count(rec: &[u8]) -> usize {
    (be32(rec, 0x24) & 0xFFFF) as usize
}

fn index_count(rec: &[u8]) -> usize {
    (be32(rec, 0x24) >> 16) as usize
}

pub fn uv_set_count(rec: &[u8]) -> usize {
    uv_layout(rec).2
}

/// (first UV byte offset, stride, UV set count): half2 UV sets from offsets-word byte 2 to the vertex end.
fn uv_layout(rec: &[u8]) -> (usize, usize, usize) {
    let uv0 = ((be32(rec, 0x1C) >> 8) & 0xFF) as i64;
    let stride = ((be32(rec, 0x58) >> 8) & 0xFF) as i64;
    (
        uv0 as usize,
        stride as usize,
        (stride - uv0).div_euclid(4).max(0) as usize,
    )
}

fn signed(v: u32, bits: u32) -> i32 {
    if v >> (bits - 1) != 0 {
        v as i32 - (1 << bits)
    } else {
        v as i32
    }
}

pub fn strips_to_tris(idx: &[u16]) -> Vec<u32> {
    let mut tris = Vec::new();
    let mut seg: Vec<u32> = Vec::new();
    for &i in idx.iter().chain(std::iter::once(&RESTART)) {
        if i == RESTART {
            for k in 0..seg.len().saturating_sub(2) {
                let (a, b, c) = (seg[k], seg[k + 1], seg[k + 2]);
                if a != b && b != c && a != c {
                    if k % 2 == 0 {
                        tris.extend([a, b, c]);
                    } else {
                        tris.extend([b, a, c]);
                    }
                }
            }
            seg.clear();
        } else {
            seg.push(i as u32);
        }
    }
    tris
}

fn indices(rec: &[u8], scv: &[u8]) -> Vec<u16> {
    let ioff = be32(rec, 0x5C) as usize;
    (0..index_count(rec))
        .map(|i| be16(scv, ioff + 2 * i))
        .collect()
}

/// Lowest vertex colour alpha byte of a mesh (0xFF = 1.0).
pub fn min_vertex_alpha(rec: &[u8], scv: &[u8]) -> u8 {
    let (vc, voff, coff) = (
        vertex_count(rec),
        be32(rec, 0x40) as usize,
        (be32(rec, 0x1C) & 0xFF) as usize,
    );
    let stride = ((be32(rec, 0x58) >> 8) & 0xFF) as usize;
    (0..vc)
        .map(|v| scv[voff + v * stride + coff + 3])
        .min()
        .unwrap_or(255)
}

fn half2(scv: &[u8], o: usize) -> [f32; 2] {
    [
        half::f16::from_bits(be16(scv, o)).to_f32(),
        half::f16::from_bits(be16(scv, o + 2)).to_f32(),
    ]
}

/// UV set k (clamped to the mesh's last set), 2 floats per vertex.
pub fn uv_set(rec: &[u8], scv: &[u8], k: usize) -> Vec<f32> {
    let (uv0, stride, n) = uv_layout(rec);
    let k = k.min(n.saturating_sub(1));
    let (vc, voff) = (vertex_count(rec), be32(rec, 0x40) as usize);
    (0..vc)
        .flat_map(|v| half2(scv, voff + v * stride + uv0 + 4 * k))
        .collect()
}

/// A packed 11/11/10 normal, normalised.
fn normal(w: u32) -> [f64; 3] {
    let v = [
        signed(w & 0x7FF, 11) as f64 / 1023.0,
        signed((w >> 11) & 0x7FF, 11) as f64 / 1023.0,
        signed(w >> 22, 10) as f64 / 511.0,
    ];
    let ln = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let ln = if ln == 0.0 { 1.0 } else { ln };
    [v[0] / ln, v[1] / ln, v[2] / ln]
}

/// A decoded mesh: positions (f32 values as f64), and little-endian glTF data.
pub struct Decoded {
    pub pos: Vec<f64>,
    pub nrm: Vec<f32>,
    pub col: Vec<f32>,
    pub t0: Vec<f32>,
    pub t1: Option<Vec<f32>>,
    pub tris: Vec<u32>,
}

/// Positions and triangles only.
pub fn decode_positions(rec: &[u8], scv: &[u8]) -> (Vec<f64>, Vec<u32>) {
    let (vc, voff) = (vertex_count(rec), be32(rec, 0x40) as usize);
    let stride = uv_layout(rec).1;
    let pos = (0..vc)
        .flat_map(|v| (0..3).map(move |i| bef32(scv, voff + v * stride + 4 * i) as f64))
        .collect();
    (pos, strips_to_tris(&indices(rec, scv)))
}

/// glTF data of a mesh. `first_uv` / `second_uv`: UV set indices for uv0 and uv1 (None: no uv1). Normals are as
/// stored; `normals::repair` fixes the faulty ones per object.
///
/// Record: +0x1C offsets word (normal byte 3, colour byte 0), +0x24 counts (lo16 vertices, hi16 indices),
/// +0x40 vertex offset, +0x58 stride word, +0x5C index offset. Vertex: f32x3 position, packed 11/11/10 normal,
/// RGBA8 colour (0xFF = 1.0; the game's shaders multiply the diffuse by it; RGB exported linear), half2 UV sets.
pub fn decode_mesh(rec: &[u8], scv: &[u8], first_uv: usize, second_uv: Option<usize>) -> Decoded {
    let (vc, voff) = (vertex_count(rec), be32(rec, 0x40) as usize);
    let offs = be32(rec, 0x1C);
    let (noff, coff) = ((offs >> 24) as usize, (offs & 0xFF) as usize);
    let (uv0, stride, _) = uv_layout(rec);
    let mut pos = Vec::with_capacity(vc * 3);
    let mut nrm = Vec::with_capacity(vc * 3);
    let mut col = Vec::with_capacity(vc * 4);
    let mut t0 = Vec::with_capacity(vc * 2);
    let mut t1 = Vec::new();
    for v in 0..vc {
        let o = voff + v * stride;
        pos.extend((0..3).map(|i| bef32(scv, o + 4 * i) as f64));
        nrm.extend(normal(be32(scv, o + noff)).map(|x| x as f32));
        let c = &scv[o + coff..o + coff + 4];
        // the game multiplies by the stored (gamma-space) colour; glTF COLOR_0 is linear
        let unit = |i: usize| c[i] as f64 / 255.0;
        col.extend([
            srgb_to_linear(unit(0)) as f32,
            srgb_to_linear(unit(1)) as f32,
            srgb_to_linear(unit(2)) as f32,
            unit(3) as f32,
        ]);
        t0.extend(half2(scv, o + uv0 + 4 * first_uv));
        if let Some(s) = second_uv {
            t1.extend(half2(scv, o + uv0 + 4 * s));
        }
    }
    let tris = strips_to_tris(&indices(rec, scv));
    Decoded {
        pos,
        nrm,
        col,
        t0,
        t1: second_uv.map(|_| t1),
        tris,
    }
}
