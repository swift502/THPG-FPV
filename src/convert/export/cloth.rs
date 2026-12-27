//! Flags and banners (`data/cloth.json`): what the app's breeze (`sway.wesl`, glTF attribute `_SWAY`) needs at each of
//! their vertices, the game's own: how far it moves along the sheet's horizontal normal (x, z) and the wave running
//! over the sheet, as radians per metre along its horizontal axis and upwards. A sheet is held still at a flag's hoist
//! (the top edge for a hung one) and along a banner's top. Tall banners don't ripple: they swing, and get how far
//! down each vertex is instead of the wave.

use std::collections::HashMap;

use super::mesh::MeshData;
use crate::convert::lists;

/// Pieces this close (metres) are one sheet: its two faces and seams.
const JOIN: f64 = 0.25;
/// A flag's free end moves this far per metre of its length, a banner's bottom per metre of its height.
const FLAG_REACH: f64 = 0.12;
const BANNER_REACH: f64 = 0.05;
/// Wavelengths, in flag lengths and banner widths.
const FLAG_WAVE: f64 = 0.9;
const HUNG_FLAG_WAVE: f64 = 1.8;
const BANNER_WAVE: f64 = 1.5;
/// The wave of a `billows` banner, metres: the widest banners' own.
const BILLOW_WAVE: f64 = 17.6;

#[derive(Clone, Copy)]
enum Kind {
    Flag,
    HungFlag,
    Banner,
    Billow,
}

/// The mesh's `_SWAY`, if its material is cloth.
pub fn sway(mesh: &MeshData) -> Option<Vec<f32>> {
    let lists = &lists::get().cloth;
    let kind = if lists.flags.contains(&mesh.key) {
        Kind::Flag
    } else if lists.hung_flags.contains(&mesh.key) {
        Kind::HungFlag
    } else if lists.billows.contains(&mesh.key) {
        Kind::Billow
    } else if lists.banners.contains(&mesh.key) {
        Kind::Banner
    } else {
        return None;
    };
    let mut sway = vec![0.0; 4 * mesh.p.len() / 3];
    for sheet in sheets(mesh) {
        motion(mesh, &sheet, kind, &mut sway);
    }
    if let Some(&factor) = lists.reach.get(&mesh.key) {
        for v in sway.as_chunks_mut::<4>().0 {
            v[0] *= factor as f32;
            v[1] *= factor as f32;
        }
    }
    Some(sway)
}

fn point(mesh: &MeshData, v: usize) -> [f64; 3] {
    std::array::from_fn(|k| mesh.p[3 * v + k])
}

/// The vertices of each sheet: connected pieces whose bounds touch.
fn sheets(mesh: &MeshData) -> Vec<Vec<usize>> {
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let n = mesh.p.len() / 3;
    let mut parent: Vec<usize> = (0..n).collect();
    let mut used = vec![false; n];
    for &[a, b, c] in mesh.idx.as_chunks::<3>().0 {
        for v in [b, c] {
            let (x, y) = (find(&mut parent, a as usize), find(&mut parent, v as usize));
            parent[x] = y;
        }
        for v in [a, b, c] {
            used[v as usize] = true;
        }
    }
    let mut pieces: HashMap<usize, Vec<usize>> = HashMap::new();
    for v in (0..n).filter(|&v| used[v]) {
        pieces.entry(find(&mut parent, v)).or_default().push(v);
    }
    let mut pieces: Vec<Vec<usize>> = pieces.into_values().collect();
    pieces.sort_by_key(|p| p[0]);
    let mut sheets: Vec<Vec<usize>> = Vec::new();
    for mut piece in pieces {
        let mut i = 0;
        while i < sheets.len() {
            let (a, b) = (bounds(mesh, &piece), bounds(mesh, &sheets[i]));
            if (0..3).all(|k| a.0[k] <= b.1[k] + JOIN && b.0[k] <= a.1[k] + JOIN) {
                piece.extend(sheets.swap_remove(i));
                // the grown sheet may now touch ones already passed
                i = 0;
            } else {
                i += 1;
            }
        }
        sheets.push(piece);
    }
    sheets
}

fn bounds(mesh: &MeshData, verts: &[usize]) -> ([f64; 3], [f64; 3]) {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for &v in verts {
        for (k, x) in point(mesh, v).into_iter().enumerate() {
            lo[k] = lo[k].min(x);
            hi[k] = hi[k].max(x);
        }
    }
    (lo, hi)
}

/// The range of `f` over the vertices.
fn range(verts: &[usize], f: impl Fn(usize) -> f64) -> (f64, f64) {
    verts
        .iter()
        .map(|&v| f(v))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
            (lo.min(x), hi.max(x))
        })
}

/// Marks a swinging banner in the wave's place (`sway.wesl`).
const SWING: f64 = 100.0;
/// This much of a swinging banner's height, from the top, is wrapped around its rod and stays put.
const WRAPPED: f64 = 0.1;

/// Writes a sheet's `_SWAY`.
fn motion(mesh: &MeshData, verts: &[usize], kind: Kind, sway: &mut [f32]) {
    let mean = |verts: &[usize]| -> [f64; 3] {
        std::array::from_fn(|k| {
            verts.iter().map(|&v| mesh.p[3 * v + k]).sum::<f64>() / verts.len().max(1) as f64
        })
    };
    // the sheet's horizontal axis (the major one of its x, z spread) and normal
    let centre = mean(verts);
    let (mut xx, mut xz, mut zz) = (0.0, 0.0, 0.0);
    for &v in verts {
        let p = point(mesh, v);
        let (x, z) = (p[0] - centre[0], p[2] - centre[2]);
        xx += x * x;
        xz += x * z;
        zz += z * z;
    }
    let angle = 0.5 * f64::atan2(2.0 * xz, xx - zz);
    let (hz, hx) = angle.sin_cos();
    let normal = [hz, -hx];

    // where the sheet is held: 0 there, 1 at its freest
    let (held, travel, length): (Box<dyn Fn(usize) -> f64>, [f64; 3], f64) = match kind {
        Kind::Flag => {
            let (lo, hi) = range(verts, |v| f64::from(mesh.t0[2 * v]));
            let along = move |v: usize| (f64::from(mesh.t0[2 * v]) - lo) / (hi - lo).max(1e-6);
            let end = |at: f64| {
                let edge: Vec<usize> = verts
                    .iter()
                    .copied()
                    .filter(|&v| (along(v) - at).abs() < 0.05)
                    .collect();
                mean(&edge)
            };
            let (hoist, fly) = (end(0.0), end(1.0));
            let d: [f64; 3] = std::array::from_fn(|k| fly[k] - hoist[k]);
            let len = d.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-6);
            let travel = d.map(|x| x / len);
            let (near, far) = range(verts, |v| {
                let p = point(mesh, v);
                (0..3).map(|k| p[k] * travel[k]).sum()
            });
            (Box::new(along), travel, far - near)
        }
        Kind::HungFlag => {
            // each column of the texture's grid hangs from its own top vertex
            let column = |v: usize| (mesh.t0[2 * v + 1] * 100.0).round() as i32;
            let (bottom, top) = range(verts, |v| mesh.p[3 * v + 1]);
            let mut tops: HashMap<i32, (f64, f64)> = HashMap::new();
            for &v in verts {
                let y = mesh.p[3 * v + 1];
                let e = tops.entry(column(v)).or_insert((y, y));
                *e = (e.0.min(y), e.1.max(y));
            }
            let length = tops
                .values()
                .map(|(lo, hi)| hi - lo)
                .fold(1e-6, f64::max)
                .min(top - bottom);
            let held = move |v: usize| (tops[&column(v)].1 - mesh.p[3 * v + 1]) / length;
            (Box::new(held), [0.0, -1.0, 0.0], length)
        }
        Kind::Banner | Kind::Billow => {
            let (bottom, top) = range(verts, |v| mesh.p[3 * v + 1]);
            let height = (top - bottom).max(1e-6);
            let (left, right) = range(verts, |v| mesh.p[3 * v] * hx + mesh.p[3 * v + 2] * hz);
            let width = right - left;
            // along a wide banner, down a tall one
            let travel = if matches!(kind, Kind::Billow) || width > 1.2 * height {
                [hx, 0.0, hz]
            } else {
                [0.0, -1.0, 0.0]
            };
            let held = move |v: usize| (top - mesh.p[3 * v + 1]) / height;
            (Box::new(held), travel, width.max(height))
        }
    };
    let (reach, wave) = match kind {
        Kind::Flag => (FLAG_REACH * length, FLAG_WAVE * length),
        Kind::HungFlag => (FLAG_REACH * length, HUNG_FLAG_WAVE * length),
        Kind::Banner | Kind::Billow => {
            let (bottom, top) = range(verts, |v| mesh.p[3 * v + 1]);
            let wave = match kind {
                Kind::Billow => BILLOW_WAVE,
                _ => BANNER_WAVE * length,
            };
            (BANNER_REACH * (top - bottom), wave)
        }
    };
    let k = std::f64::consts::TAU / wave.max(0.5);
    let along = k * (travel[0] * hx + travel[2] * hz);
    let up = k * travel[1];
    // a tall banner, whose wave would run down it
    let swings = matches!(kind, Kind::Banner) && travel[1] < 0.0;
    for &v in verts {
        let down = held(v).clamp(0.0, 1.0);
        let amount = if swings {
            reach * ((down - WRAPPED) / (1.0 - WRAPPED)).max(0.0)
        } else {
            reach * down
        };
        let (z, w) = if swings { (down, SWING) } else { (along, up) };
        let data = [normal[0] * amount, normal[1] * amount, z, w];
        for (i, x) in data.into_iter().enumerate() {
            sway[4 * v + i] = x as f32;
        }
    }
}
