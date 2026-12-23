//! Rebuilds the selected objects' normals in local space. Smooth across shared edges up to 60 degrees,
//! including UV and material seams. Each triangle corner contributes its angle, so a diagonal across a
//! flat quad doesn't give that side extra weight.

mod objects;

use std::collections::HashMap;

use super::cross;

pub use objects::{OBJECTS, PARTS};

type Vec3 = [f64; 3];
type Point = [u64; 3];

const COS_60: f64 = 0.5;

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: Vec3) -> Vec3 {
    let len = dot(v, v).sqrt();
    if len > 0.0 {
        v.map(|c| c / len)
    } else {
        [0.0; 3]
    }
}

fn point(p: Vec3) -> Point {
    // Match exact source positions, including +0 and -0.
    p.map(|x| if x == 0.0 { 0 } else { x.to_bits() })
}

struct Corner {
    index: usize,
    prev: Point,
    next: Point,
    normal: Vec3,
    angle: f64,
}

/// One normal per triangle corner, in input order. A shared vertex may need different normals on either
/// side of a crease. Faces touching at just one point aren't neighbours.
pub fn rebuild<'a>(parts: impl Iterator<Item = (&'a [f64], &'a [u32])>) -> Vec<[f32; 3]> {
    let mut at = HashMap::<Point, Vec<Corner>>::new();
    let mut out = Vec::new();
    for (positions, indices) in parts {
        let positions = positions.as_chunks::<3>().0;
        for tri in indices.as_chunks::<3>().0 {
            let p = tri.map(|v| positions[v as usize]);
            let edge = |i: usize, j: usize| std::array::from_fn(|k| p[j][k] - p[i][k]);
            let normal = unit(cross(edge(0, 1), edge(0, 2)));
            for i in 0..3 {
                let index = out.len();
                out.push([0.0, 1.0, 0.0]);
                if normal == [0.0; 3] {
                    continue;
                }
                let (prev, next) = ((i + 2) % 3, (i + 1) % 3);
                let angle = dot(unit(edge(i, prev)), unit(edge(i, next)))
                    .clamp(-1.0, 1.0)
                    .acos();
                at.entry(point(p[i])).or_default().push(Corner {
                    index,
                    prev: point(p[prev]),
                    next: point(p[next]),
                    normal,
                    angle,
                });
            }
        }
    }

    let mut fan = Vec::new();
    for corners in at.values() {
        for (start, corner) in corners.iter().enumerate() {
            // Walk around the vertex without crossing a sharp edge or drifting more than 60° from this face.
            fan.clear();
            fan.push(start);
            let mut cursor = 0;
            while cursor < fan.len() {
                let from = &corners[fan[cursor]];
                cursor += 1;
                for (j, to) in corners.iter().enumerate() {
                    if (from.next == to.prev || from.prev == to.next)
                        && dot(from.normal, to.normal) >= COS_60
                        && dot(corner.normal, to.normal) >= COS_60
                        && !fan.contains(&j)
                    {
                        fan.push(j);
                    }
                }
            }
            // Sum in the same order for all corners in a smooth fan.
            fan.sort_unstable();
            let mut sum = [0.0; 3];
            for &j in &fan {
                let c = &corners[j];
                for (s, n) in sum.iter_mut().zip(c.normal) {
                    *s += c.angle * n;
                }
            }
            out[corner.index] = unit(sum).map(|v| v as f32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooths_across_a_seam_up_to_sixty_degrees() {
        let a = [0., 0., 0., 1., 0., 0., 0., 1., 0.];
        let tri = [0, 1, 2];
        for degrees in [45_f64, 60., 61., 90.] {
            let (s, c) = degrees.to_radians().sin_cos();
            let b = [1., 0., 0., -0., 0., 0., 0., -c, s];
            let n = rebuild([(&a[..], &tri[..]), (&b[..], &tri[..])].into_iter());
            if degrees <= 60. {
                assert_eq!(n[0], n[4]);
                assert_eq!(n[1], n[3]);
                assert!((n[0][1] - (degrees.to_radians() / 2.).sin() as f32).abs() < 1e-6);
            } else {
                assert_eq!(n[0], [0., 0., 1.]);
                assert_eq!(n[4], n[5]);
            }
        }
    }

    #[test]
    fn touching_at_one_point_does_not_smooth() {
        let positions = [0., 0., 0., 1., 0., 0., 0., 1., 0., -1., 0., 0., 0., -1., 1.];
        let indices = [0, 1, 2, 0, 3, 4];
        let n = rebuild(std::iter::once((&positions[..], &indices[..])));
        assert_eq!(n[0], [0., 0., 1.]);
        assert!(n[3][1] > 0.7);
    }
}
