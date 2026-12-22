//! Repairs stored vertex normals that don't match their faces.
//!
//! - **FDR billboards** have world-space normals on local panels and scrambled frame normals. Each flat face
//!   has its own vertices, so both can use face normals.
//! - **Turned objects** (billboards, ad panels, posters, lamp posts, news boxes, a few trees; ~80 map-wide) store
//!   every normal turned a quarter about the vertical. They're turned back, which keeps their smoothing.
//! - **Sideways meshes** (~30 map-wide after the turn: ad panels, gates, signs) store normals lying in their faces'
//!   planes, often with no rotation explaining them (zero or scrambled data). Their normals are rebuilt from the
//!   faces. A quarter-turned mesh inside an object whose other meshes are fine ends up here too.

use super::cross;

/// A decoded mesh's positions and triangles, and its normals to repair.
pub struct Mesh<'a> {
    pub material: u32,
    pub pos: &'a [f64],
    pub tris: &'a [u32],
    pub nrm: &'a mut [f32],
}

/// Shared by the FDR billboard frames. Their panels use different ad materials.
const FDR_BILLBOARD_FRAME: u32 = 0x331ACE99;

/// An object's turn is taken when its stored normals barely agree with the faces (area-weighted alignment below
/// this) ...
const TURN_MAX_AS_IS: f64 = 0.35;
/// ... and a quarter turn clearly does (above this).
const TURN_MIN: f64 = 0.8;
/// A vertex normal this far from its face (|cos| below) lies nearly in the face's plane.
const SIDEWAYS_COS: f64 = 0.3;

/// Rebuilds FDR billboards directly. Otherwise try a quarter turn over the whole object, then rebuild each
/// mesh that is still mostly sideways.
pub fn repair(meshes: &mut [Mesh]) {
    if meshes.iter().any(|m| m.material == FDR_BILLBOARD_FRAME) {
        for mesh in meshes {
            face_normals(mesh);
        }
        return;
    }
    let quarter = object_turn(meshes);
    for mesh in meshes {
        if quarter != 0 {
            for n in mesh.nrm.as_chunks_mut::<3>().0 {
                *n = turn(quarter, n.map(f64::from)).map(|x| x as f32);
            }
        }
        if sideways(mesh) {
            face_normals(mesh);
        }
    }
}

/// `n` turned `t` quarters about Y.
fn turn(t: usize, n: [f64; 3]) -> [f64; 3] {
    match t {
        1 => [-n[2], n[1], n[0]],
        2 => [-n[0], n[1], -n[2]],
        3 => [n[2], n[1], -n[0]],
        _ => n,
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Each triangle's vertex indices, its (area-scaled) face normal and the sum of its stored vertex normals.
fn faces<'a>(mesh: &'a Mesh) -> impl Iterator<Item = ([usize; 3], [f64; 3], [f64; 3])> + 'a {
    let (p, n) = (mesh.pos, &*mesh.nrm);
    mesh.tris.as_chunks::<3>().0.iter().map(move |t| {
        let [a, b, c] = t.map(|v| v as usize);
        let e1 = std::array::from_fn(|i| p[3 * b + i] - p[3 * a + i]);
        let e2 = std::array::from_fn(|i| p[3 * c + i] - p[3 * a + i]);
        let vn = std::array::from_fn(|i| {
            n[3 * a + i] as f64 + n[3 * b + i] as f64 + n[3 * c + i] as f64
        });
        ([a, b, c], cross(e1, e2), vn)
    })
}

/// Quarter turns about Y (0, 1 or 3) that line an object's stored normals up with its faces.
fn object_turn(meshes: &[Mesh]) -> usize {
    let mut score = [0.0f64; 4];
    let mut total = 0.0;
    for (_, f, vn) in meshes.iter().flat_map(faces) {
        for t in [0, 1, 3] {
            score[t] += dot(f, turn(t, vn)) / 3.0;
        }
        total += dot(f, f).sqrt();
    }
    if total <= 0.0 || score[0] / total > TURN_MAX_AS_IS {
        return 0;
    }
    let best = if score[3] > score[1] { 3 } else { 1 };
    if score[best] / total > TURN_MIN {
        best
    } else {
        0
    }
}

/// Whether most of a mesh's triangles have sideways normals. Normals pointing straight up are left alone: they
/// light like the ground, as foliage cards do.
fn sideways(mesh: &Mesh) -> bool {
    let (mut sideways, mut good, mut up) = (0, 0, 0);
    for ([a, ..], f, vn) in faces(mesh) {
        let area = dot(f, f).sqrt();
        if area < 1e-9 {
            continue;
        }
        if dot(f, vn).abs() / (3.0 * area) < SIDEWAYS_COS {
            sideways += 1;
            up += (mesh.nrm[3 * a + 1] > 0.9) as usize;
        } else {
            good += 1;
        }
    }
    sideways > good && sideways >= 2 && up * 2 <= sideways
}

/// Replaces a mesh's normals with its area-weighted face normals (vertices without faces keep theirs).
fn face_normals(mesh: &mut Mesh) {
    let mut acc = vec![[0.0f64; 3]; mesh.nrm.len() / 3];
    for (vs, f, _) in faces(mesh) {
        if dot(f, f).sqrt() < 1e-9 {
            continue;
        }
        for v in vs {
            for i in 0..3 {
                acc[v][i] += f[i];
            }
        }
    }
    for (n, f) in mesh.nrm.as_chunks_mut::<3>().0.iter_mut().zip(acc) {
        let len = dot(f, f).sqrt();
        if len > 1e-12 {
            *n = f.map(|x| (x / len) as f32);
        }
    }
}
