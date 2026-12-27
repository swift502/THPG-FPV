//! Lightbulbs (`data/meshes/lightbulb.glb`) on the game's wall lamps, which only had a lens flare. Every socket base
//! (a box, with a cage in front; their materials are in [`LAMPS`]) gets one, added to the lamp's own object.
//! The bulb's origin goes to the middle of the base's front face, its +Y out of it.

use std::collections::HashMap;

use bevy::gltf::gltf::Gltf as Glb;
use serde_json::json;

use super::{SceneExport, mesh::MeshData};
use crate::convert::cross;

/// (base, cage) materials: the same lamp model in two zones.
const LAMPS: [(u32, u32); 2] = [
    // Z_WP_BRIDGE
    (0xcb14_9c55, 0x65a5_3196),
    // Z_SECRET
    (0x8f7f_45bf, 0x86c9_0994),
];
/// The bulb's material, a key of our own, listed in `data/emissive.json`.
const BULB: u32 = 0xc4a1_0000;
/// Bright warm white, linear. Emissive materials glow in their base colour.
const COLOUR: [f64; 4] = [1.0, 0.76, 0.46, 1.0];
/// A cage belongs to the base it is within this many metres of.
const CAGE_REACH: f64 = 0.8;

type Vec3 = [f64; 3];

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|k| a[k] - b[k])
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(a: Vec3) -> Vec3 {
    let l = dot(a, a).sqrt().max(1e-12);
    a.map(|x| x / l)
}

fn point(p: &[f64], i: usize) -> Vec3 {
    [p[3 * i], p[3 * i + 1], p[3 * i + 2]]
}

/// The separate pieces of a mesh: triangles connected through shared positions (to a millimetre).
fn pieces(p: &[f64], idx: &[u32]) -> Vec<Vec<[u32; 3]>> {
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut ids = HashMap::new();
    let id: Vec<usize> = (0..p.len() / 3)
        .map(|i| {
            let next = ids.len();
            *ids.entry(point(p, i).map(|x| (x * 1000.0).round() as i64))
                .or_insert(next)
        })
        .collect();
    let mut parent: Vec<usize> = (0..ids.len()).collect();
    let triangles = idx.as_chunks::<3>().0;
    for tri in triangles {
        let a = find(&mut parent, id[tri[0] as usize]);
        for &v in &tri[1..] {
            let b = find(&mut parent, id[v as usize]);
            parent[b] = a;
        }
    }
    let mut out = indexmap::IndexMap::<usize, Vec<[u32; 3]>>::new();
    for tri in triangles {
        let root = find(&mut parent, id[tri[0] as usize]);
        out.entry(root).or_default().push(*tri);
    }
    out.into_values().collect()
}

/// Where a bulb goes on a base: the middle of its front face and the direction it faces.
fn mount(p: &[f64], base: &[[u32; 3]], cages: &[Vec3]) -> Option<(Vec3, Vec3)> {
    let corners: Vec<Vec3> = base
        .iter()
        .flatten()
        .map(|&i| point(p, i as usize))
        .collect();
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in &corners {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    let centre: Vec3 = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    let near: Vec<Vec3> = cages
        .iter()
        .map(|&v| sub(v, centre))
        .filter(|&d| dot(d, d) < CAGE_REACH * CAGE_REACH)
        .collect();
    if near.is_empty() {
        return None;
    }
    let toward = normalize(std::array::from_fn(|k| near.iter().map(|d| d[k]).sum()));
    // the box face most nearly facing the cage, whichever way it is wound
    let face = base
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| point(p, i as usize));
            normalize(cross(sub(b, a), sub(c, a)))
        })
        .max_by(|a, b| dot(*a, toward).abs().total_cmp(&dot(*b, toward).abs()))?;
    let out = face.map(|x| x * dot(face, toward).signum());
    let depth = corners
        .iter()
        .map(|&v| dot(sub(v, centre), out))
        .fold(0.0, f64::max);
    Some((std::array::from_fn(|k| centre[k] + depth * out[k]), out))
}

impl SceneExport<'_> {
    /// The bulbs for an object's lamps, as one mesh; None if it has none.
    pub(super) fn bulbs(&mut self, meshes: &[MeshData]) -> Option<MeshData> {
        let cages: Vec<Vec3> = meshes
            .iter()
            .filter(|m| LAMPS.iter().any(|&(_, cage)| m.key == cage))
            .flat_map(|m| (0..m.p.len() / 3).map(|i| point(&m.p, i)))
            .collect();
        let mounts: Vec<(Vec3, Vec3)> = meshes
            .iter()
            .filter(|m| LAMPS.iter().any(|&(base, _)| m.key == base))
            .flat_map(|m| {
                pieces(&m.p, &m.idx)
                    .iter()
                    .filter_map(|base| mount(&m.p, base, &cages))
                    .collect::<Vec<_>>()
            })
            .collect();
        if mounts.is_empty() {
            return None;
        }

        let glb = Glb::from_slice(include_bytes!("../../../data/meshes/lightbulb.glb"))
            .expect("lightbulb GLB");
        // the mesh alone: where it sits in the Blender scene doesn't matter
        let source = glb.meshes().next().expect("lightbulb mesh");
        let primitive = source.primitives().next().expect("lightbulb primitive");
        let reader = primitive.reader(|_| glb.blob.as_deref());
        let positions: Vec<[f32; 3]> = reader.read_positions().expect("positions").collect();
        let normals: Vec<[f32; 3]> = reader.read_normals().expect("normals").collect();
        let indices: Vec<u32> = reader.read_indices().expect("indices").into_u32().collect();

        let (mut p, mut nrm, mut idx) = (Vec::new(), Vec::new(), Vec::new());
        for (origin, up) in mounts {
            let side = if up[1].abs() < 0.99 {
                [0.0, 1.0, 0.0]
            } else {
                [0.0, 0.0, 1.0]
            };
            let x = normalize(cross(up, side));
            let z = cross(x, up);
            let turn = |v: [f32; 3]| -> Vec3 {
                std::array::from_fn(|k| {
                    x[k] * f64::from(v[0]) + up[k] * f64::from(v[1]) + z[k] * f64::from(v[2])
                })
            };
            let first = (p.len() / 3) as u32;
            for (&position, &normal) in positions.iter().zip(&normals) {
                let v = turn(position);
                p.extend((0..3).map(|k| origin[k] + v[k]));
                nrm.extend(turn(normal).map(|x| x as f32));
            }
            idx.extend(indices.iter().map(|&i| first + i));
        }

        let material = *self.bulb_material.get_or_insert_with(|| {
            self.g.add(
                "materials",
                json!({"name": format!("{BULB:08x}"),
                    "pbrMetallicRoughness": {"baseColorFactor": COLOUR, "metallicFactor": 0.0,
                        "roughnessFactor": 0.4}}),
            )
        });
        Some(MeshData::untextured(material, BULB, p, nrm, idx))
    }
}
