//! Static world collision from a zone's Havok 4.6 packfile (.hkc, big-endian PS3).
//!
//! Reads the body that owns the level's static geometry: triangle subparts (already in world space), boxes wrapped in
//! hkConvexTransformShape and cylinders. Moving props are skipped. The game gives foliage no collision, so it is
//! absent.

use std::collections::HashMap;

use super::pak::{be16, be32, bef32};

/// World-space triangles as a flat list of floats (9 per triangle).
pub fn world_collision(hk: &[u8]) -> Vec<f32> {
    let mut out: Vec<f64> = Vec::new();
    if hk.len() < 4 || &hk[..4] != b"\x57\xe0\xe0\x57" {
        return vec![];
    }
    let mut secs: HashMap<String, [usize; 6]> = HashMap::new();
    for i in 0..be32(hk, 0x14) as usize {
        let o = 0x40 + i * 0x30;
        let raw = &hk[o..o + 20];
        let name = raw.split(|&b| b == 0).next().unwrap_or(&[]);
        secs.insert(
            String::from_utf8_lossy(name).into_owned(),
            std::array::from_fn(|k| be32(hk, o + 20 + 4 * k) as usize),
        );
    }
    let (Some(cn), Some(data)) = (secs.get("__classnames__"), secs.get("__data__")) else {
        return vec![];
    };
    let cn = cn[0];
    let [start, local_off, global_off, virtual_off, end, _] = *data;

    let table = |lo: usize, hi: usize, n: usize| -> Vec<Vec<u32>> {
        (lo..hi)
            .step_by(4 * n)
            .filter(|o| start + o + 4 * n <= hk.len())
            .map(|o| {
                (0..n)
                    .map(|k| be32(hk, start + o + 4 * k))
                    .collect::<Vec<u32>>()
            })
            .filter(|r| r[0] != 0xFFFFFFFF)
            .collect()
    };
    let local: HashMap<usize, usize> = table(local_off, global_off, 2)
        .into_iter()
        .map(|r| (r[0] as usize, r[1] as usize))
        .collect();
    let glob: HashMap<usize, usize> = table(global_off, virtual_off, 3)
        .into_iter()
        .map(|r| (r[0] as usize, r[2] as usize))
        .collect();
    let mut objects: Vec<(usize, String)> = table(virtual_off, end, 3)
        .into_iter()
        .map(|r| {
            let c = cn + r[2] as usize;
            let e = c + hk[c..].iter().position(|&b| b == 0).unwrap_or(0);
            (
                r[0] as usize,
                String::from_utf8_lossy(&hk[c..e]).into_owned(),
            )
        })
        .collect();
    objects.sort();

    // objects follow their owning body in data order; the level is the body grouped with the hkPhysicsSystem
    let mut groups: Vec<Vec<(usize, String)>> = Vec::new();
    for (s, name) in objects {
        if name == "hkRigidBody" || name == "hkSimpleShapePhantom" {
            groups.push(vec![]);
        } else if let Some(g) = groups.last_mut() {
            g.push((s, name));
        }
    }
    let world = groups
        .into_iter()
        .find(|g| g.iter().any(|(_, n)| n == "hkPhysicsSystem"))
        .unwrap_or_default();

    let floats = |o: usize, n: usize| -> Vec<f64> {
        (0..n)
            .map(|k| bef32(hk, start + o + 4 * k) as f64)
            .collect()
    };
    let u32_at = |o: usize| be32(hk, start + o) as usize;

    for (s, name) in world {
        if name == "hkNxStorageExtendedMeshShapeMeshSubpartStorage" {
            let (nv, ni) = (u32_at(s + 0x0C), u32_at(s + 0x18));
            if nv == 0 || ni == 0 {
                continue;
            }
            let (Some(&vo), Some(&io)) = (local.get(&(s + 0x08)), local.get(&(s + 0x14))) else {
                continue;
            };
            let v = floats(vo, nv * 4);
            let idx: Vec<usize> = (0..ni)
                .map(|k| be16(hk, start + io + 2 * k) as usize)
                .collect();
            for t in (0..ni).step_by(4) {
                // 3 indices + 1 padding per triangle
                for &i in &idx[t..(t + 3).min(ni)] {
                    out.extend(&v[i * 4..i * 4 + 3]);
                }
            }
        } else if name == "hkConvexTransformShape" && glob.contains_key(&(s + 0x18)) {
            let m = floats(s + 0x20, 16); // 3 rotation columns + translation, each a vec4
            let h = floats(glob[&(s + 0x18)] + 0x20, 3);
            let mut corners = Vec::new();
            for x in [-h[0], h[0]] {
                for y in [-h[1], h[1]] {
                    for z in [-h[2], h[2]] {
                        corners.push(
                            [0, 1, 2].map(|k| m[12 + k] + m[k] * x + m[4 + k] * y + m[8 + k] * z),
                        );
                    }
                }
            }
            for [a, b, c, d] in [
                [0, 1, 3, 2],
                [4, 6, 7, 5],
                [0, 4, 5, 1],
                [2, 3, 7, 6],
                [0, 2, 6, 4],
                [1, 5, 7, 3],
            ] {
                for i in [a, b, c, a, c, d] {
                    out.extend(corners[i]);
                }
            }
        } else if name == "hkCylinderShape" {
            let a = floats(s + 0x20, 4);
            let b = floats(s + 0x30, 3);
            out.extend(cylinder([a[0], a[1], a[2]], [b[0], b[1], b[2]], a[3], 10));
        }
    }
    out.into_iter().map(|x| x as f32).collect()
}

fn cross(p: [f64; 3], q: [f64; 3]) -> [f64; 3] {
    [
        p[1] * q[2] - p[2] * q[1],
        p[2] * q[0] - p[0] * q[2],
        p[0] * q[1] - p[1] * q[0],
    ]
}

fn cylinder(a: [f64; 3], b: [f64; 3], r: f64, sides: usize) -> Vec<f64> {
    let axis = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let n = (axis.iter().map(|x| x * x).sum::<f64>()).sqrt();
    if n < 1e-6 {
        return vec![];
    }
    let axis = axis.map(|x| x / n);
    let rf = if axis[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = cross(axis, rf);
    let un = (u.iter().map(|x| x * x).sum::<f64>()).sqrt();
    let u = u.map(|x| x / un);
    let w = cross(axis, u);
    let ring: Vec<[f64; 3]> = (0..sides)
        .map(|i| {
            let t = 2.0 * std::f64::consts::PI * i as f64 / sides as f64;
            [0, 1, 2].map(|k| r * (t.cos() * u[k] + t.sin() * w[k]))
        })
        .collect();
    let lo: Vec<[f64; 3]> = ring
        .iter()
        .map(|p| [0, 1, 2].map(|k| a[k] + p[k]))
        .collect();
    let hi: Vec<[f64; 3]> = ring
        .iter()
        .map(|p| [0, 1, 2].map(|k| b[k] + p[k]))
        .collect();
    let mut out = Vec::new();
    for i in 0..sides {
        let j = (i + 1) % sides;
        for tri in [
            [lo[i], hi[i], hi[j]],
            [lo[i], hi[j], lo[j]],
            [a, lo[j], lo[i]],
            [b, hi[i], hi[j]],
        ] {
            for p in tri {
                out.extend(p);
            }
        }
    }
    out
}
