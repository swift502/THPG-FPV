//! The lightmap's layout: pieces of the map's meshes unfolded flat (charts) at one density, packed into one atlas. Each
//! chart has a texel of padding on every side, sampled from the closest point on its triangles. Meshes only split
//! vertices at seams, and keep their triangle order for collision and reports.
//!
//! The atlas is baked in square tiles, rasterised here to a surface sample per texel.

use bevy::{pbr::MAP_LIGHT_UV, platform::collections::HashMap, prelude::*};
use rayon::prelude::*;

use super::{MAX_DENOISE_PASSES, geometry::Surface};

/// Lightmap texels per metre, shared by every zone.
const DENSITY: f32 = 2.0;
pub(super) const WIDTH: u32 = 8192;
/// A tile's side; `lightmap.wgsl` has the same.
pub(super) const TILE: u32 = 128;
const COLUMNS: u32 = WIDTH / TILE;

/// The side of a tile as it is traced: each 3x3 denoising pass uses up a texel of overlap on all four sides.
pub(super) fn pitch(passes: u32) -> u32 {
    TILE + 2 * passes
}

/// Its corners' world positions, each with a component of its albedo in `w`.
pub(super) type Triangle = [[f32; 4]; 3];
/// A rasterised texel: triangle, chart (0: empty), and the bits of two barycentric weights.
pub(super) type Sample = [u32; 4];
pub(super) type MappedMeshes = Vec<(Entity, Mesh)>;

pub(super) struct Atlas {
    pub triangles: Vec<Triangle>,
    /// Each triangle's corner normals in world space, packed (`unpack4x8snorm`): the receivers' smooth shading.
    pub normals: Vec<[u32; 3]>,
    /// The first `casters` triangles are the ray scene, each with its emission (see [`Surface`]).
    pub casters: usize,
    pub emission: Vec<[f32; 4]>,
    pub height: u32,
    /// Of the layout and the ray scene, for the cache key.
    pub checksum: u32,
    /// Each triangle's corners in texels, and its chart (0: none).
    uv: Vec<[Vec2; 3]>,
    chart: Vec<u32>,
    /// Each tile's triangles.
    bins: Vec<Vec<u32>>,
}

/// Connected triangles, unfolded flat.
struct Chart {
    faces: Vec<usize>,
    size: UVec2,
    smooth: bool,
}

fn point(t: &Triangle, i: usize) -> Vec3 {
    Vec3::from_slice(&t[i])
}

fn normal(t: &Triangle) -> Vec3 {
    (point(t, 1) - point(t, 0))
        .cross(point(t, 2) - point(t, 0))
        .normalize_or_zero()
}

/// `unpack4x8snorm`'s inverse.
fn pack_normal(n: Vec3) -> u32 {
    let [x, y, z] = (n * 127.0).round().to_array().map(|c| c as i8 as u8);
    u32::from_le_bytes([x, y, z, 0])
}

/// The corner normals of a mesh's triangles. A `caster`'s normals that lean away from their face (bad data) give way to
/// the face's; what rays pass through keeps its own (foliage has its plant's normals).
fn corner_normals(
    s: &Surface,
    faces: &[[u32; 3]],
    triangles: &[Triangle],
) -> impl Iterator<Item = [u32; 3]> {
    let normals = s
        .mesh
        .attribute(Mesh::ATTRIBUTE_NORMAL)
        .and_then(|a| a.as_float3());
    let to_world = s.transform.matrix3.inverse().transpose();
    faces.iter().zip(triangles).map(move |(face, t)| {
        let flat = normal(t);
        face.map(|i| {
            let smooth = normals.map_or(flat, |n| {
                (to_world * Vec3::from(n[i as usize])).normalize_or_zero()
            });
            let bad = smooth == Vec3::ZERO || (s.caster && smooth.dot(flat) < 0.2);
            pack_normal(if bad { flat } else { smooth })
        })
    })
}

/// The cosine of the sharpest bend between neighbours in one chart, 40 degrees: curves join, box corners don't.
const BEND: f32 = 0.766;

/// The triangles already laid in an unfolded chart, by the 4 m cells they cover.
#[derive(Default)]
struct Laid {
    cells: HashMap<IVec2, Vec<usize>>,
    bounds: Option<(Vec2, Vec2)>,
}

impl Laid {
    fn span(t: &[Vec2; 3]) -> (Vec2, Vec2) {
        (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]))
    }

    fn add(&mut self, i: usize, plan: &[[Vec2; 3]]) {
        let (lo, hi) = Self::span(&plan[i]);
        let (a, b) = self.bounds.unwrap_or((lo, hi));
        self.bounds = Some((a.min(lo), b.max(hi)));
        let (lo, hi) = ((lo / 4.0).floor().as_ivec2(), (hi / 4.0).floor().as_ivec2());
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                self.cells.entry(ivec2(x, y)).or_default().push(i);
            }
        }
    }

    /// Whether triangle `i` overlaps none of them and keeps the chart under 500 m.
    fn fits(&self, i: usize, plan: &[[Vec2; 3]]) -> bool {
        let (lo, hi) = Self::span(&plan[i]);
        let (a, b) = self.bounds.unwrap_or((lo, hi));
        if (b.max(hi) - a.min(lo)).max_element() > 500.0 {
            return false;
        }
        let (lo, hi) = ((lo / 4.0).floor().as_ivec2(), (hi / 4.0).floor().as_ivec2());
        (lo.y..=hi.y).all(|y| {
            (lo.x..=hi.x).all(|x| {
                let near = self.cells.get(&ivec2(x, y));
                near.is_none_or(|near| near.iter().all(|&j| !overlap(&plan[i], &plan[j])))
            })
        })
    }
}

/// Whether two triangles cover common area (more than touching).
fn overlap(a: &[Vec2; 3], b: &[Vec2; 3]) -> bool {
    [a, b].iter().all(|t| {
        (0..3).all(|k| {
            let axis = (t[(k + 1) % 3] - t[k]).perp().normalize_or_zero();
            let range = |t: &[Vec2; 3]| {
                let p = t.map(|v| v.dot(axis));
                (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]))
            };
            let ((al, ah), (bl, bh)) = (range(a), range(b));
            ah.min(bh) - al.max(bl) > 0.002
        })
    })
}

/// Cuts a mesh (its triangles start at `base`) into charts and gives them UVs in texels from the chart's corner. A
/// chart grows across shared edges (by position) that bend less than [`BEND`], hinging each neighbour flat, unless it
/// would overlap: the denoiser stops at chart edges, and their two sides end up visibly apart.
///
/// A smooth-shaded chart puts texel centres on its corners, not padding around them: most are smaller than a texel,
/// and neighbours must agree at the vertices they share, or each shows as a flat facet.
fn unwrap(
    triangles: &[Triangle],
    normals: &[[u32; 3]],
    indices: &[[u32; 3]],
    base: usize,
    uv: &mut [[Vec2; 3]],
    charts: &mut Vec<Chart>,
) {
    // By position, not index: meshes split vertices inside flat walls, and each chart there is denoised on its own.
    let edge = |i: usize, k: usize| {
        [k, (k + 1) % 3].map(|k| (point(&triangles[base + i], k) * 1000.0).round().as_ivec3())
    };
    let mut edges: HashMap<_, Vec<_>> = HashMap::default();
    for i in 0..indices.len() {
        for k in 0..3 {
            edges.entry(edge(i, k)).or_default().push(i);
        }
    }
    let mut seen = vec![false; indices.len()];
    let mut plan = vec![[Vec2::ZERO; 3]; indices.len()];
    for start in 0..indices.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let t = &triangles[base + start];
        let n = normal(t);
        if n == Vec3::ZERO {
            continue;
        }
        let origin = point(t, 0);
        // the chart's corners laid flat, in metres
        let along = (point(t, 1) - origin).normalize_or_zero();
        let up = n.cross(along);
        plan[start] = std::array::from_fn(|k| {
            let p = point(t, k) - origin;
            vec2(p.dot(along), p.dot(up))
        });
        let mut laid = Laid::default();
        laid.add(start, &plan);
        let mut faces = vec![base + start];
        let mut cursor = 0;
        while cursor < faces.len() {
            let face = faces[cursor] - base;
            for k in 0..3 {
                let [a, b] = edge(face, k);
                // a neighbour runs the shared edge the other way
                for &j in edges.get(&[b, a]).into_iter().flatten() {
                    if seen[j] {
                        continue;
                    }
                    let other = &triangles[base + j];
                    let m = normal(other);
                    if m == Vec3::ZERO || m.dot(normal(&triangles[base + face])) < BEND {
                        continue;
                    }
                    // hinge it flat around the shared edge
                    let Some(l) = (0..3).find(|&l| edge(j, l) == [b, a]) else {
                        continue;
                    };
                    let (from, to) = (plan[face][k], plan[face][(k + 1) % 3]);
                    let d = (to - from).normalize_or_zero();
                    let pa = point(other, (l + 1) % 3);
                    let e = (point(other, l) - pa).normalize_or_zero();
                    let third = point(other, (l + 2) % 3) - pa;
                    let x = third.dot(e);
                    let y = (third - e * x).length();
                    plan[j][(l + 1) % 3] = from;
                    plan[j][l] = to;
                    plan[j][(l + 2) % 3] = from + d * x + vec2(d.y, -d.x) * y;
                    if !laid.fits(j, &plan) {
                        continue;
                    }
                    laid.add(j, &plan);
                    seen[j] = true;
                    faces.push(base + j);
                }
            }
            cursor += 1;
        }
        let smooth = faces.iter().any(|&id| {
            let flat = pack_normal(normal(&triangles[id]));
            normals[id].iter().any(|&c| c != flat)
        });
        // a lone triangle can be sheared so that all three corners get their own texel
        if smooth && faces.len() == 1 {
            let longest = (0..3)
                .max_by(|&i, &j| {
                    let edge = |k| point(t, (k + 1) % 3).distance_squared(point(t, (k + 2) % 3));
                    edge(i).total_cmp(&edge(j))
                })
                .unwrap_or(0);
            let [a, b, c] = [0, 1, 2].map(|k| (longest + k) % 3);
            let texels = |k| {
                (point(t, a).distance(point(t, k)) * DENSITY)
                    .ceil()
                    .max(1.0)
            };
            let size = vec2(texels(b), texels(c));
            uv[base + start][a] = Vec2::splat(0.5);
            uv[base + start][b] = vec2(0.5 + size.x, 0.5);
            uv[base + start][c] = vec2(0.5, 0.5 + size.y);
            charts.push(Chart {
                faces,
                smooth,
                size: size.as_uvec2() + 1,
            });
            continue;
        }
        // Try all three edge directions to avoid wasting space on diagonal strips.
        let mut best = f32::INFINITY;
        let mut size = UVec2::ZERO;
        for i in 0..3 {
            let x = (plan[start][(i + 1) % 3] - plan[start][i]).normalize_or_zero();
            if x == Vec2::ZERO {
                continue;
            }
            let project = |p: Vec2| vec2(p.dot(x), x.perp_dot(p)) * DENSITY;
            let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
            for &id in &faces {
                for k in 0..3 {
                    let p = project(plan[id - base][k]);
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
            let span = (hi - lo).ceil().max(Vec2::ONE);
            let extent = span + if smooth { 1.0 } else { 2.0 };
            // smooth: stretched from the first texel centre to the last; flat: a texel of padding
            let (scale, inset) = if smooth {
                (span / (hi - lo).max(Vec2::splat(1e-6)), 0.5)
            } else {
                (Vec2::ONE, 1.0)
            };
            let area = extent.x * extent.y;
            if area >= best {
                continue;
            }
            best = area;
            let rotate = extent.y > extent.x;
            size = if rotate { extent.yx() } else { extent }.as_uvec2();
            for &id in &faces {
                uv[id] = std::array::from_fn(|k| {
                    let p = (project(plan[id - base][k]) - lo) * scale + inset;
                    if rotate { p.yx() } else { p }
                });
            }
        }
        charts.push(Chart {
            faces,
            size,
            smooth,
        });
    }
}

/// A chart id's bit for a smooth-shaded chart, mirrored in `lightmap.wgsl`.
const SMOOTH: u32 = 1 << 31;

/// Places the charts in rows, tallest first, moving their UVs. Returns each triangle's chart (from 1, 0: none) and
/// the atlas's height.
fn pack(mut charts: Vec<Chart>, uv: &mut [[Vec2; 3]]) -> Result<(Vec<u32>, u32), String> {
    charts.sort_by_key(|c| std::cmp::Reverse(c.size.y));
    let mut chart = vec![0; uv.len()];
    let mut at = UVec2::ZERO;
    let mut row = 0;
    for (i, c) in charts.into_iter().enumerate() {
        if c.size.x > WIDTH {
            return Err("Lightmap chart wider than atlas".into());
        }
        if at.x + c.size.x > WIDTH {
            at = uvec2(0, at.y + row);
            row = 0;
        }
        for face in c.faces {
            chart[face] = (i as u32 + 1) | if c.smooth { SMOOTH } else { 0 };
            for v in &mut uv[face] {
                *v += at.as_vec2();
            }
        }
        row = row.max(c.size.y);
        at.x += c.size.x;
    }
    Ok((chart, (at.y + row).next_multiple_of(TILE)))
}

/// The triangles each tile needs: with the charts' padding and the widest filter's overlap, so every pass count can
/// use them.
fn bin(uv: &[[Vec2; 3]], chart: &[u32], height: u32) -> Vec<Vec<u32>> {
    let margin = (MAX_DENOISE_PASSES + 1) as f32;
    let last = vec2(WIDTH as f32, height as f32) - 1.0;
    let mut bins = vec![Vec::new(); (COLUMNS * (height / TILE)) as usize];
    for (i, &[a, b, c]) in uv.iter().enumerate() {
        if chart[i] == 0 {
            continue;
        }
        let lo = (a.min(b).min(c) - margin).as_uvec2() / TILE;
        let hi = (a.max(b).max(c) + margin).min(last).as_uvec2() / TILE;
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                bins[(y * COLUMNS + x) as usize].push(i as u32);
            }
        }
    }
    bins
}

impl Atlas {
    /// Lays out the receivers of `surfaces` (casters first), which get their UVs as `MAP_LIGHT_UV`. `limit`: the GPU's
    /// largest texture.
    pub fn build(surfaces: Vec<Surface>, limit: u32) -> Result<(Self, MappedMeshes), String> {
        let mut triangles = Vec::new();
        let mut normals = Vec::new();
        let mut emission = Vec::new();
        let mut casters = 0;
        let mut uv = Vec::new();
        let mut charts = Vec::new();
        let mut receivers = Vec::new();
        for s in surfaces {
            let positions = s
                .mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|a| a.as_float3())
                .ok_or("GI needs float positions")?;
            let indices: Vec<_> = s
                .mesh
                .indices()
                .ok_or("GI needs indexed meshes")?
                .iter()
                .map(|i| i as u32)
                .collect();
            let faces = indices.as_chunks::<3>().0;
            let first = triangles.len();
            triangles.extend(faces.iter().map(|face| {
                std::array::from_fn(|k| {
                    let p = positions[face[k] as usize].into();
                    s.transform
                        .transform_point3(p)
                        .extend(s.colour[k])
                        .to_array()
                })
            }));
            normals.extend(corner_normals(&s, faces, &triangles[first..]));
            if s.caster {
                casters = triangles.len();
                emission.resize(casters, s.emission.to_array());
            }
            uv.resize(triangles.len(), [Vec2::ZERO; 3]);
            if s.receiver {
                unwrap(&triangles, &normals, faces, first, &mut uv, &mut charts);
                receivers.push((s.entity, s.mesh, first..triangles.len()));
            }
        }
        if casters == 0 || charts.is_empty() {
            return Err("No geometry for the lightmap".into());
        }
        let count = charts.len();
        let (chart, height) = pack(charts, &mut uv)?;
        if height.max(WIDTH) > limit {
            return Err(format!(
                "Lightmap {WIDTH}x{height} exceeds GPU limit {limit}"
            ));
        }
        info!(
            "GI: {count} charts, {WIDTH}x{height} at {DENSITY} texels/m, {casters} occluder triangles"
        );
        let size = vec2(WIDTH as f32, height as f32);
        let meshes = receivers
            .into_par_iter()
            .map(|(entity, mut mesh, range)| {
                let coords: Vec<_> = uv[range]
                    .iter()
                    .flatten()
                    .map(|&v| (v / size).to_array())
                    .collect();
                mesh.duplicate_vertices();
                mesh.insert_attribute(MAP_LIGHT_UV, coords);
                mesh.merge_duplicate_vertices().expect("unindexed map mesh");
                (entity, mesh)
            })
            .collect();
        let mut hash = crc32fast::Hasher::new();
        hash.update(bytemuck::cast_slice(&triangles));
        hash.update(bytemuck::cast_slice(&normals));
        hash.update(bytemuck::cast_slice(&uv));
        hash.update(bytemuck::cast_slice(&emission));
        hash.update(&(casters as u32).to_le_bytes());
        let atlas = Self {
            bins: bin(&uv, &chart, height),
            triangles,
            normals,
            emission,
            casters,
            height,
            checksum: hash.finalize(),
            uv,
            chart,
        };
        Ok((atlas, meshes))
    }

    pub fn tiles(&self) -> usize {
        self.bins.len()
    }

    /// The size of its texels, four half floats each.
    pub fn bytes(&self) -> usize {
        WIDTH as usize * self.height as usize * 8
    }

    fn origin(tile: usize) -> UVec2 {
        uvec2(tile as u32 % COLUMNS, tile as u32 / COLUMNS) * TILE
    }

    /// A tile's samples with its overlap. They are computed in atlas coordinates, so tiles agree on the texels they
    /// share, ray seeds included.
    pub fn raster(&self, tile: usize, passes: u32) -> Vec<Sample> {
        let origin = Self::origin(tile).as_vec2() - passes as f32;
        let pitch = pitch(passes);
        let pixels = (pitch * pitch) as usize;
        let mut samples = vec![[0; 4]; pixels];
        let mut distance = vec![2.01; pixels];
        for &face in &self.bins[tile] {
            let [a, b, c] = self.uv[face as usize];
            let lo = (a.min(b).min(c) - origin - 1.0).floor().as_uvec2();
            let hi = (a.max(b).max(c) - origin + 1.0)
                .ceil()
                .as_uvec2()
                .min(UVec2::splat(pitch));
            let (e, f) = (b - a, c - a);
            let det = e.perp_dot(f);
            if det.abs() < 1e-12 {
                continue;
            }
            for y in lo.y..hi.y {
                for x in lo.x..hi.x {
                    let index = (y * pitch + x) as usize;
                    if distance[index] == 0.0 {
                        continue;
                    }
                    let p = origin + vec2(x as f32, y as f32) + 0.5;
                    let q = p - a;
                    let mut w = vec2(q.perp_dot(f), e.perp_dot(q)) / det;
                    let mut d = 0.0;
                    if w.min_element() < 0.0 || w.x + w.y > 1.0 {
                        d = f32::INFINITY;
                        for (v, edge, start, delta) in [
                            (a, e, Vec2::ZERO, Vec2::X),
                            (a, f, Vec2::ZERO, Vec2::Y),
                            (b, c - b, Vec2::X, Vec2::Y - Vec2::X),
                        ] {
                            let t = ((p - v).dot(edge) / edge.length_squared()).clamp(0.0, 1.0);
                            let error = (v + edge * t - p).length_squared();
                            if error < d {
                                d = error;
                                w = start + t * delta;
                            }
                        }
                    }
                    if d < distance[index] {
                        distance[index] = d;
                        samples[index] = [
                            face,
                            self.chart[face as usize],
                            w.x.to_bits(),
                            w.y.to_bits(),
                        ];
                    }
                }
            }
        }
        samples
    }
}

#[cfg(test)]
pub(super) mod tests {
    use bevy::{
        math::Affine3A,
        mesh::{Indices, PrimitiveTopology},
    };

    use super::*;

    /// A square, facing up.
    pub fn panel(y: f32, half: f32, receiver: bool) -> Surface {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, default());
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [-half, y, -half],
                [-half, y, half],
                [half, y, half],
                [half, y, -half],
            ],
        );
        mesh.insert_indices(Indices::U32(vec![0, 1, 2, 0, 2, 3]));
        Surface {
            entity: Entity::PLACEHOLDER,
            mesh,
            transform: Affine3A::IDENTITY,
            colour: Vec3::splat(0.5),
            emission: Vec4::ZERO,
            caster: true,
            receiver,
        }
    }

    #[test]
    fn separate_placements_keep_density_and_padding() {
        let (atlas, meshes) =
            Atlas::build(vec![panel(0., 2., true), panel(0.01, 2., true)], WIDTH).unwrap();
        assert_eq!(atlas.chart[0], atlas.chart[1]);
        assert_ne!(atlas.chart[1], atlas.chart[2]);
        let tile = atlas.raster(0, 1);
        for (i, (_, mesh)) in meshes.iter().enumerate() {
            assert_eq!(mesh.indices().unwrap().len(), 6);
            assert_eq!(mesh.count_vertices(), 4);
            let [a, b, _] = atlas.uv[2 * i];
            assert_eq!(a.distance(b), 4.0 * DENSITY);
            for y in 1..=10 {
                for x in 1..=10 {
                    assert_eq!(
                        tile[y * pitch(1) as usize + x + 10 * i][1],
                        atlas.chart[2 * i]
                    );
                }
            }
        }
        assert_eq!(tile[pitch(1) as usize + 21][1], 0);
    }

    #[test]
    fn pass_through_panel_keeps_its_lightmap_and_changes_the_cache_key() {
        let build = |caster| {
            let mut grate = panel(0.01, 2., true);
            grate.caster = caster;
            Atlas::build(vec![panel(0., 2., true), grate], WIDTH).unwrap()
        };
        let (solid, _) = build(true);
        let (open, meshes) = build(false);
        assert_eq!(open.casters, 2);
        assert_eq!(solid.casters, 4);
        assert_eq!(meshes.len(), 2);
        assert_eq!(open.uv, solid.uv);
        assert_ne!(open.checksum, solid.checksum);
    }

    #[test]
    fn neighbouring_tiles_share_filter_samples() {
        let (atlas, _) = Atlas::build(vec![panel(0., 40., true)], WIDTH).unwrap();
        for passes in 1..=MAX_DENOISE_PASSES {
            let left = atlas.raster(0, passes);
            let right = atlas.raster(1, passes);
            let stride = pitch(passes) as usize;
            let overlap = (2 * passes) as usize;
            assert_ne!(right[stride * 64][1], 0);
            for (a, b) in left.chunks_exact(stride).zip(right.chunks_exact(stride)) {
                assert_eq!(&a[stride - overlap..], &b[..overlap]);
            }
        }
    }
}
