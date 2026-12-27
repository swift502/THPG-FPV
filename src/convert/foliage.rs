//! Foliage normals and wind sway. Trees, bushes and grass are crossed cards; lit by their own face normals, every card shows as a
//! flat plane with its own brightness. Instead each card's vertices get the normal of an ellipsoid around its plant
//! (a crown, a bush, a tuft), so the cards shade as one soft volume: lit on the sun side, dark underneath.
//!
//! Plants aren't separate objects: one mesh can hold a row of trees. Cards (connected triangles) are grouped by
//! nearness, and groups wider than a plant are split by k-means.
//!
//! The same plants say how far each vertex moves in the app's breeze (glTF attribute `_SWAY`, metres): nothing at
//! the plant's foot, the most at its top.
//!
//! Foliage is what the drone flies through (`no_collision.json`, the materials with a cut-out): the same list
//! names the running water and spray sheets, which blend.

use std::collections::HashMap;

/// Cards whose centres are this close (metres) belong to the same plant.
const LINK: f64 = 1.2;
/// Groups wider than this (metres) are split into plants about `PLANT` wide.
const MAX_PLANT: f64 = 11.0;
const PLANT: f64 = 7.0;
/// The ellipsoid's smallest radius (metres): a lone grass card still gets rounded normals.
const MIN_RADIUS: f64 = 0.3;
/// Normals lean up by this much: crowns face the sky more than the ground.
const UP_BIAS: f64 = 0.15;
/// The top of a plant sways this far (metres), plus `SWAY_PER_METRE` of its height, up to `MAX_SWAY`.
const SWAY: f64 = 0.063;
const SWAY_PER_METRE: f64 = 0.027;
const MAX_SWAY: f64 = 0.216;

/// A mesh's positions (xyz, f64), triangles, and the normals (xyz, f32) and sway (four per vertex, the first how far it moves) to write.
pub struct Part<'a> {
    pub pos: &'a [f64],
    pub tris: &'a [u32],
    pub nrm: &'a mut [f32],
    pub sway: &'a mut [f32],
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(parent, a), find(parent, b));
    if a != b {
        parent[a.max(b)] = a.min(b);
    }
}

/// How far a vertex `height` above the foot of a plant `tall` metres high sways. Crowns, unlike tufts and bushes,
/// hang above their trunk, so their lowest leaves move a little too.
fn sway(height: f64, tall: f64) -> f64 {
    let crown = ((tall - 1.5) / 2.5).clamp(0.0, 1.0) * 0.35;
    // flat cover (fallen leaves) stays put
    let up = (height / tall.max(0.3)).clamp(0.0, 1.0);
    (crown + (1.0 - crown) * up) * (SWAY + SWAY_PER_METRE * tall).min(MAX_SWAY)
}

/// Rewrites the normals of every part (one scene object's foliage meshes) to their plants' ellipsoid normals, and
/// gives their vertices their sway.
pub fn crown_normals(parts: &mut [Part]) {
    // cards: connected vertices of each part
    struct Card {
        part: usize,
        verts: Vec<usize>,
        centre: [f64; 3],
    }
    let mut cards = Vec::new();
    for (pi, p) in parts.iter().enumerate() {
        let n = p.pos.len() / 3;
        let mut parent: Vec<usize> = (0..n).collect();
        for &[a, b, c] in p.tris.as_chunks::<3>().0 {
            union(&mut parent, a as usize, b as usize);
            union(&mut parent, a as usize, c as usize);
        }
        let mut used = vec![false; n];
        for &i in p.tris {
            used[i as usize] = true;
        }
        let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
        for v in (0..n).filter(|&v| used[v]) {
            groups.entry(find(&mut parent, v)).or_default().push(v);
        }
        for (_, verts) in groups {
            let mut c = [0.0; 3];
            for &v in &verts {
                for k in 0..3 {
                    c[k] += p.pos[3 * v + k];
                }
            }
            let c = c.map(|x| x / verts.len() as f64);
            cards.push(Card {
                part: pi,
                verts,
                centre: c,
            });
        }
    }
    if cards.is_empty() {
        return;
    }
    // plants: cards linked by nearness (a grid of LINK-sized cells)
    let cell = |c: [f64; 3]| c.map(|x| (x / LINK).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
    for (i, c) in cards.iter().enumerate() {
        grid.entry(cell(c.centre)).or_default().push(i);
    }
    let mut parent: Vec<usize> = (0..cards.len()).collect();
    for (i, c) in cards.iter().enumerate() {
        let [x, y, z] = cell(c.centre);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &j in grid.get(&[x + dx, y + dy, z + dz]).into_iter().flatten() {
                        if j > i {
                            let d: f64 = (0..3)
                                .map(|k| (c.centre[k] - cards[j].centre[k]).powi(2))
                                .sum();
                            if d < LINK * LINK {
                                union(&mut parent, i, j);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..cards.len() {
        groups.entry(find(&mut parent, i)).or_default().push(i);
    }
    let bounds = |members: &[usize]| {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for &i in members {
            let c = &cards[i];
            let p = &parts[c.part];
            for &v in &c.verts {
                for k in 0..3 {
                    lo[k] = lo[k].min(p.pos[3 * v + k]);
                    hi[k] = hi[k].max(p.pos[3 * v + k]);
                }
            }
        }
        (lo, hi)
    };
    let mut plants: Vec<Vec<usize>> = Vec::new();
    for (_, members) in groups {
        let (lo, hi) = bounds(&members);
        let (wx, wz) = (hi[0] - lo[0], hi[2] - lo[2]);
        if wx.max(wz) <= MAX_PLANT {
            plants.push(members);
            continue;
        }
        // k-means on the horizontal card centres, seeded on a grid over the bounds
        let (nx, nz) = (
            (wx / PLANT).ceil().max(1.0) as usize,
            (wz / PLANT).ceil().max(1.0) as usize,
        );
        let mut seeds: Vec<[f64; 2]> = (0..nx * nz)
            .map(|s| {
                let (i, j) = (s % nx, s / nx);
                [
                    lo[0] + wx * (i as f64 + 0.5) / nx as f64,
                    lo[2] + wz * (j as f64 + 0.5) / nz as f64,
                ]
            })
            .collect();
        let mut assign = vec![0usize; members.len()];
        for _ in 0..10 {
            for (a, &i) in assign.iter_mut().zip(&members) {
                let c = cards[i].centre;
                *a = (0..seeds.len())
                    .min_by(|&p, &q| {
                        let d = |s: [f64; 2]| (c[0] - s[0]).powi(2) + (c[2] - s[1]).powi(2);
                        d(seeds[p]).total_cmp(&d(seeds[q]))
                    })
                    .unwrap();
            }
            let mut sum = vec![[0.0, 0.0, 0.0]; seeds.len()];
            for (&a, &i) in assign.iter().zip(&members) {
                sum[a][0] += cards[i].centre[0];
                sum[a][1] += cards[i].centre[2];
                sum[a][2] += 1.0;
            }
            for (s, t) in seeds.iter_mut().zip(&sum) {
                if t[2] > 0.0 {
                    *s = [t[0] / t[2], t[1] / t[2]];
                }
            }
        }
        let mut split: Vec<Vec<usize>> = vec![Vec::new(); seeds.len()];
        for (&a, &i) in assign.iter().zip(&members) {
            split[a].push(i);
        }
        plants.extend(split.into_iter().filter(|s| !s.is_empty()));
    }
    let shapes: Vec<_> = plants
        .into_iter()
        .map(|members| {
            let (lo, hi) = bounds(&members);
            let c: [f64; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
            let r: [f64; 3] = std::array::from_fn(|k| ((hi[k] - lo[k]) / 2.0).max(MIN_RADIUS));
            (members, c, r, lo[1], hi[1] - lo[1])
        })
        .collect();
    for (members, c, r, foot, tall) in shapes {
        for &i in &members {
            let card = &cards[i];
            let p = &mut parts[card.part];
            for &v in &card.verts {
                p.sway[4 * v] = sway(p.pos[3 * v + 1] - foot, tall) as f32;
                // the ellipsoid's gradient at the vertex
                let mut n: [f64; 3] =
                    std::array::from_fn(|k| (p.pos[3 * v + k] - c[k]) / (r[k] * r[k]));
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                n = if len > 1e-9 {
                    n.map(|x| x / len)
                } else {
                    [0.0, 1.0, 0.0]
                };
                n[1] += UP_BIAS;
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                for k in 0..3 {
                    p.nrm[3 * v + k] = (n[k] / len) as f32;
                }
            }
        }
    }
}
