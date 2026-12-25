//! Planar charts at a fixed world density. Split vertices only at seams and
//! keep triangle order for collision and reports. Each chart owns a texel of
//! padding on every side, sampled from the closest point on its triangles.

use super::geometry::Surface;
use bevy::{pbr::MAP_LIGHT_UV, platform::collections::HashMap, prelude::*};
use rayon::prelude::*;

/// Lightmap texels per metre, shared by every zone.
const DENSITY: f32 = 2.0;
pub(super) const WIDTH: u32 = 8192;
pub(super) const TILE: u32 = 128;
/// Each 3x3 pass consumes one pixel of overlap on all four sides.
pub(super) fn pitch(passes: u32) -> u32 {
    TILE + 2 * passes
}

// xyz = world position, w = one component of the triangle's albedo.
pub(super) type Triangle = [[f32; 4]; 3];
pub(super) type MappedMeshes = Vec<(Entity, Mesh)>;

pub(super) struct Atlas {
    pub triangles: Vec<Triangle>,
    /// Linear emission and sidedness for each caster, in primitive order.
    pub emission: Vec<[f32; 4]>,
    pub casters: usize,
    pub height: u32,
    pub checksum: u32,
    uv: Vec<[Vec2; 3]>,
    chart: Vec<u32>,
    bins: Vec<Vec<u32>>,
}

struct Chart {
    faces: Vec<usize>,
    size: UVec2,
}

fn point(t: &Triangle, i: usize) -> Vec3 {
    Vec3::from_slice(&t[i])
}

fn normal(t: &Triangle) -> Vec3 {
    (point(t, 1) - point(t, 0))
        .cross(point(t, 2) - point(t, 0))
        .normalize_or_zero()
}

/// Grow only across shared edges with the same facing and plane.
fn unwrap(
    triangles: &[Triangle],
    indices: &[[u32; 3]],
    base: usize,
    uv: &mut [[Vec2; 3]],
    charts: &mut Vec<Chart>,
) {
    let mut links = vec![[usize::MAX; 3]; indices.len()];
    let mut edges: HashMap<_, _> = HashMap::default();
    for (i, t) in indices.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if let Some((j, l)) = edges.remove(&(b, a)) {
                links[i][k] = j;
                links[j][l] = i;
            } else {
                edges.insert((a, b), (i, k));
            }
        }
    }
    let mut seen = vec![false; indices.len()];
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
        let mut faces = vec![base + start];
        let mut cursor = 0;
        while cursor < faces.len() {
            for j in links[faces[cursor] - base] {
                if j == usize::MAX || seen[j] {
                    continue;
                }
                let other = &triangles[base + j];
                if normal(other).dot(n) > 0.9999
                    && (0..3).all(|k| (point(other, k) - origin).dot(n).abs() < 0.01)
                {
                    seen[j] = true;
                    faces.push(base + j);
                }
            }
            cursor += 1;
        }
        // Try all three edge directions to avoid wasting space on diagonal strips.
        let mut best = f32::INFINITY;
        let mut size = UVec2::ZERO;
        for i in 0..3 {
            let x = (point(t, (i + 1) % 3) - point(t, i)).normalize_or_zero();
            if x == Vec3::ZERO {
                continue;
            }
            let y = n.cross(x);
            let project = |v: Vec3| vec2((v - origin).dot(x), (v - origin).dot(y)) * DENSITY;
            let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
            for &id in &faces {
                for k in 0..3 {
                    let p = project(point(&triangles[id], k));
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
            let extent = (hi - lo).ceil().max(Vec2::ONE) + 2.0;
            let area = extent.x * extent.y;
            if area >= best {
                continue;
            }
            best = area;
            let rotate = extent.y > extent.x;
            size = if rotate { extent.yx() } else { extent }.as_uvec2();
            for &id in &faces {
                uv[id] = std::array::from_fn(|k| {
                    let p = project(point(&triangles[id], k)) - lo + 1.0;
                    if rotate { p.yx() } else { p }
                });
            }
        }
        charts.push(Chart { faces, size });
    }
}

impl Atlas {
    pub fn build(surfaces: Vec<Surface>, limit: u32) -> Result<(Self, MappedMeshes), String> {
        let mut triangles = Vec::new();
        let mut uv = Vec::new();
        let mut meshes = Vec::new();
        let mut charts = Vec::new();
        let mut casters = 0;
        let mut emission = Vec::new();
        for s in surfaces {
            let positions = s
                .mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .ok_or("GI needs float positions")?;
            let indices: Vec<_> = s.mesh.indices().unwrap().iter().map(|i| i as u32).collect();
            let faces = indices.as_chunks::<3>().0;
            let base = triangles.len();
            triangles.extend(faces.iter().map(|idx| {
                std::array::from_fn(|k| {
                    let p = s
                        .transform
                        .transform_point3(positions[idx[k] as usize].into());
                    p.extend(s.colour[k]).to_array()
                })
            }));
            if s.caster {
                casters = triangles.len();
                emission.resize(casters, s.emission.to_array());
            }
            uv.resize(triangles.len(), [Vec2::ZERO; 3]);
            if s.receiver {
                unwrap(&triangles, faces, base, &mut uv, &mut charts);
                meshes.push((s.entity, s.mesh, base..triangles.len()));
            }
        }
        if casters == 0 || charts.is_empty() {
            return Err("No geometry for the lightmap".into());
        }
        charts.sort_by_key(|c| std::cmp::Reverse(c.size.y));
        let mut chart = vec![0; triangles.len()];
        let (mut x, mut y, mut row) = (0, 0, 0);
        let count = charts.len();
        for (i, c) in charts.into_iter().enumerate() {
            if c.size.x > WIDTH {
                return Err("Lightmap chart wider than atlas".into());
            }
            if x + c.size.x > WIDTH {
                y += row;
                row = 0;
                x = 0
            }
            for face in c.faces {
                chart[face] = i as u32 + 1;
                for u in &mut uv[face] {
                    *u += vec2(x as f32, y as f32)
                }
            }
            row = row.max(c.size.y);
            x += c.size.x;
        }
        let height = (y + row).next_multiple_of(TILE);
        if height.max(WIDTH) > limit {
            return Err(format!(
                "Lightmap {WIDTH}x{height} exceeds GPU limit {limit}"
            ));
        }
        info!(
            "GI: {count} charts, {WIDTH}x{height} at {DENSITY} texels/m, {casters} occluder triangles"
        );
        let dims = vec2(WIDTH as f32, height as f32);
        let meshes = meshes
            .into_par_iter()
            .map(|(entity, mut mesh, range)| {
                let coords: Vec<_> = uv[range]
                    .iter()
                    .flatten()
                    .map(|&v| (v / dims).to_array())
                    .collect();
                mesh.duplicate_vertices();
                mesh.insert_attribute(MAP_LIGHT_UV, coords);
                mesh.merge_duplicate_vertices().expect("unindexed map mesh");
                (entity, mesh)
            })
            .collect();
        let mut hash = crc32fast::Hasher::new();
        hash.update(bytemuck::cast_slice(&triangles));
        hash.update(bytemuck::cast_slice(&uv));
        hash.update(bytemuck::cast_slice(&emission));
        hash.update(&(casters as u32).to_le_bytes());
        // Include chart padding and the widest filter so changing the pass
        // count can reuse the same atlas and triangle bins.
        let margin = (super::MAX_DENOISE_PASSES + 1) as f32;
        let mut bins = vec![Vec::new(); ((WIDTH / TILE) * (height / TILE)) as usize];
        for (i, &[a, b, c]) in uv.iter().enumerate() {
            if chart[i] == 0 {
                continue;
            }
            let lo = (a.min(b).min(c) - margin).as_uvec2() / TILE;
            let hi = (a.max(b).max(c) + margin).min(dims - 1.0).as_uvec2() / TILE;
            for ty in lo.y..=hi.y {
                for tx in lo.x..=hi.x {
                    bins[(ty * (WIDTH / TILE) + tx) as usize].push(i as u32)
                }
            }
        }
        Ok((
            Self {
                triangles,
                emission,
                casters,
                height,
                checksum: hash.finalize(),
                uv,
                chart,
                bins,
            },
            meshes,
        ))
    }

    pub fn tiles(&self) -> usize {
        self.bins.len()
    }

    pub fn origin(tile: usize) -> UVec2 {
        let cols = WIDTH / TILE;
        uvec2(tile as u32 % cols, tile as u32 / cols) * TILE
    }

    /// Evaluate positions in atlas coordinates so overlapping tiles use the
    /// same barycentric weights and ray seeds. Empty pixels have chart 0.
    pub fn raster(&self, tile: usize, passes: u32) -> Vec<[u32; 4]> {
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
                                w = start + t * delta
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
mod tests {
    use super::*;
    use crate::render::gi::bake::{Control, Gpu};
    use bevy::{
        math::Affine3A,
        mesh::{Indices, PrimitiveTopology},
        render::renderer::RenderQueue,
        tasks::block_on,
    };

    fn panel(y: f32, half: f32, receiver: bool) -> Surface {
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
        for passes in 1..=crate::render::gi::MAX_DENOISE_PASSES {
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

    /// Repeatable bake timing without rendering or touching the live cache.
    #[test]
    #[ignore = "requires converted Lansdowne and a Vulkan ray query device"]
    fn benchmark_lightmap() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("thpg_fpv/assets/Z_LANSDOWNE/Z_LANSDOWNE.glb");
        let glb = bevy::gltf::gltf::Gltf::open(path).unwrap();
        let mut surfaces = Vec::new();
        for node in glb.nodes() {
            let Some(mesh) = node.mesh() else { continue };
            let transform =
                Affine3A::from_mat4(Mat4::from_cols_array_2d(&node.transform().matrix()));
            for p in mesh.primitives() {
                let reader = p.reader(|_| glb.blob.as_deref());
                let positions = reader.read_positions().unwrap().collect::<Vec<_>>();
                let indices = reader.read_indices().unwrap().into_u32().collect();
                let mesh = Mesh::new(PrimitiveTopology::TriangleList, default())
                    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
                    .with_inserted_indices(Indices::U32(indices));
                surfaces.push(Surface {
                    entity: Entity::PLACEHOLDER,
                    mesh,
                    transform,
                    colour: Vec3::splat(0.5),
                    emission: Vec4::ZERO,
                    caster: true,
                    receiver: true,
                });
            }
        }
        let (atlas, _) = Atlas::build(surfaces, 16384).unwrap();
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        let adapter = block_on(instance.request_adapter(&default())).unwrap();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::EXPERIMENTAL_RAY_QUERY,
            required_limits: adapter.limits(),
            // SAFETY: exercise the same optional ray query feature as Bevy.
            experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
            ..default()
        }))
        .unwrap();
        let gpu = Gpu(device, RenderQueue::new(queue));
        let sun = crate::render::sky::SunAngles::DEFAULT.to_sun();
        eprintln!(
            "{} triangles, {} tiles",
            atlas.triangles.len(),
            atlas.tiles()
        );
        for rays in crate::render::gi::GI_RAYS {
            let start = std::time::Instant::now();
            let work = Control::default();
            let pixels = gpu.bake(&atlas, sun, rays, 1, 0.0, &work).unwrap();
            let elapsed = start.elapsed().as_secs_f32();
            let sum: f64 = pixels
                .chunks_exact(8)
                .map(|p| half::f16::from_le_bytes([p[0], p[1]]).to_f64())
                .sum();
            eprintln!(
                "{rays} samples: {elapsed:.3}s, red sum {sum:.0}, CRC {:08x}",
                crc32fast::hash(&pixels)
            );
            assert!(sum.is_finite() && sum > 0.);
            assert_eq!(
                work.done.load(std::sync::atomic::Ordering::Relaxed) as usize,
                atlas.tiles()
            );
        }
    }

    #[test]
    #[ignore = "requires a Vulkan device"]
    fn gpu_blocks_sky_behind_thin_walls() {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        let (atlas, _) = Atlas::build(
            vec![
                panel(0., 2., true),
                panel(0.01, 20., false),
                panel(0.02, 2., true),
            ],
            WIDTH,
        )
        .unwrap();
        for features in [
            wgpu::Features::empty(),
            wgpu::Features::EXPERIMENTAL_RAY_QUERY,
        ] {
            let adapter = block_on(instance.request_adapter(&default())).unwrap();
            if !adapter.features().contains(features) {
                continue;
            }
            eprintln!("Testing {:?} on {}", features, adapter.get_info().name);
            let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                required_limits: adapter.limits(),
                // SAFETY: exercise the same optional wgpu feature as Bevy on a supported adapter.
                experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
                ..default()
            }))
            .unwrap();
            let gpu = Gpu(device, RenderQueue::new(queue));
            check_emission(&gpu);
            for passes in 1..=crate::render::gi::MAX_DENOISE_PASSES {
                let pixels = gpu
                    .bake(&atlas, Vec3::Y, 256, passes, 0.0, &Control::default())
                    .unwrap();
                let pixel = |x: usize| {
                    let offset = (4 * WIDTH as usize + x) * 8;
                    &pixels[offset..offset + 8]
                };
                assert_eq!(pixel(4), [0; 8]);
                assert_eq!(&pixel(14)[6..], &half::f16::ONE.to_le_bytes());
                assert_ne!(&pixel(14)[..6], [0; 6]);
            }
        }
    }

    fn check_emission(gpu: &Gpu) {
        // Look up from the receiver at the back of a large panel.
        let bake = |mode: f32, strength: f32| {
            let mut lamp = panel(0.01, 20., false);
            lamp.emission = vec4(1., 0.25, 0., mode);
            let (atlas, _) = Atlas::build(vec![panel(0., 2., true), lamp], WIDTH).unwrap();
            let bytes = gpu
                .bake(&atlas, -Vec3::Y, 256, 1, strength, &Control::default())
                .unwrap();
            let offset = (4 * WIDTH as usize + 4) * 8;
            let pixel: [f32; 4] = std::array::from_fn(|i| {
                let j = offset + 2 * i;
                half::f16::from_le_bytes([bytes[j], bytes[j + 1]]).to_f32()
            });
            (pixel, atlas.checksum)
        };
        let (dark, key) = bake(1., 100.);
        assert_eq!(dark, [0.; 4]);
        let (lit, lit_key) = bake(2., 100.);
        assert_ne!(key, lit_key);
        assert_eq!(lit, [100., 25., 0., 0.]);
        assert_eq!(bake(2., 200.).0, [200., 50., 0., 0.]);
        assert_eq!(bake(2., 0.).0, dark);
        let (through, _) = bake(3., 100.);
        assert!(through[0] > 100. && through[2] > 0.);
        assert_eq!(through[3], 1.);
    }
}
