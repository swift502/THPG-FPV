//! Bakes the atlas on the GPU, tile by tile: rasterise on the CPU, trace the covered texels, denoise into the atlas
//! texture. The whole image is read back once at the end. Work is submitted in bounded pieces with few in flight, so
//! the app keeps rendering and a bake can be paused or cancelled.

use std::{
    collections::VecDeque,
    f32::consts::PI,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::Duration,
};

use bevy::{
    light::light_consts::lux,
    prelude::{Vec3, info},
    render::renderer::RenderQueue,
};
use bytemuck::{Pod, Zeroable};
use rayon::prelude::*;
use wgpu::{util::DeviceExt, *};

use super::{
    atlas::{Atlas, Sample, TILE, WIDTH, pitch},
    inputs::Inputs,
    lamps,
    trace::Scene,
};
use crate::shaders;

const BOUNCES: u32 = 2;
/// The shaders' workgroup size. Tracing gives a texel one workgroup.
const GROUP: u32 = 64;
const IN_FLIGHT: usize = 3;
/// A traced texel or a sample, on the GPU.
const TEXEL_BYTES: usize = 16;
/// Rows read back at once.
const READBACK_ROWS: u32 = 1024;

/// What a running bake shares with [`super::schedule`].
#[derive(Default)]
pub(super) struct Control {
    pub cancel: AtomicBool,
    pub paused: AtomicBool,
    /// Tiles finished.
    pub done: AtomicU32,
}

impl Control {
    /// Waits while paused. An error if cancelled.
    fn ready(&self) -> Result<(), String> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("GI cancelled".into());
            }
            if !self.paused.load(Ordering::Relaxed) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

/// `Settings` in `lightmap.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Settings {
    to_sun: [f32; 3],
    rays: u32,
    sun: [f32; 3],
    sky: f32,
    bounces: u32,
    passes: u32,
    first_tile: u32,
    emissive_strength: f32,
    lights: u32,
    low_emissive_strength: f32,
    /// Half the spot lights' cone, radians.
    spot_angle: f32,
    point_light_strength: f32,
    spot_light_strength: f32,
    light_radius: f32,
    casters: u32,
    _padding: u32,
}

/// The lowest a risen sun counts as, the sine of its elevation: about 1 degree.
const HORIZON: f32 = 0.02;

impl Settings {
    fn new(inputs: &Inputs) -> Self {
        let to_sun = inputs.sun.to_sun();
        // A sun on the horizon (0 or 180 degrees, either a rounding error below it too) still lights the sky: without
        // that floor the bake is all but black.
        let height = if to_sun.y > -0.001 {
            to_sun.y.max(HORIZON)
        } else {
            0.0
        };
        let raw = lux::RAW_SUNLIGHT / PI;
        // reddened by the air on the way
        let sun = if height > 0.0 {
            raw * (-Vec3::new(0.06, 0.1, 0.2) / height.max(0.05)).exp()
        } else {
            Vec3::ZERO
        };
        Self {
            to_sun: to_sun.to_array(),
            rays: inputs.rays,
            sun: sun.to_array(),
            sky: 0.15 * raw * height.sqrt() + 1.0,
            bounces: BOUNCES,
            passes: inputs.denoise_passes,
            first_tile: 0,
            emissive_strength: inputs.emissive_strength,
            lights: inputs.lights.len() as u32,
            low_emissive_strength: inputs.low_emissive_strength,
            spot_angle: (inputs.spot_angle / 2.0).to_radians(),
            point_light_strength: inputs.point_light_strength,
            spot_light_strength: inputs.spot_light_strength,
            light_radius: inputs.point_light_radius,
            casters: 0,
            _padding: 0,
        }
    }
}

/// The order a texel's workgroups take its paths in: neighbouring directions together, for traversal.
fn path_order(rays: u32) -> Vec<u32> {
    let mut order: Vec<_> = (0..rays).collect();
    let bands = ((rays as f32 / GROUP as f32).sqrt().round() as u32).max(1);
    order.sort_by_cached_key(|&i| {
        let band = i * bands / rays;
        let turn = (i as f32 * 0.618_034).fract();
        (band, turn.to_bits())
    });
    order
}

fn entry(binding: u32, resource: BindingResource<'_>) -> BindGroupEntry<'_> {
    BindGroupEntry { binding, resource }
}

/// A shader pass with everything it reads and writes.
struct Pass {
    pipeline: ComputePipeline,
    group: BindGroup,
}

impl Pass {
    fn new(device: &Device, pipeline: &ComputePipeline, entries: &[BindGroupEntry]) -> Self {
        Self {
            pipeline: pipeline.clone(),
            group: device.create_bind_group(&BindGroupDescriptor {
                label: Some("GI"),
                layout: &pipeline.get_bind_group_layout(0),
                entries,
            }),
        }
    }

    fn dispatch(&self, pass: &mut ComputePass, x: u32, y: u32) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(x, y, 1);
    }
}

/// The GPU side of one bake: buffers for a batch of tiles, and the passes over them.
struct Batch {
    /// Tiles, and samples per tile.
    tiles: usize,
    samples_per_tile: usize,
    /// The most texels traced per submission.
    texels: usize,
    settings: Settings,
    uniform: Buffer,
    samples: Buffer,
    /// The texels to trace, as indices into `samples`.
    covered: Buffer,
    trace: Pass,
    /// Every denoising pass but the last, which writes the atlas.
    smooth: Vec<Pass>,
    finish: Pass,
    output: Texture,
}

impl Batch {
    fn new(Gpu(device, queue): &Gpu, atlas: &Atlas, inputs: &Inputs) -> Self {
        let rt = device.features().contains(Features::EXPERIMENTAL_RAY_QUERY);
        let (backend, source, tiles, paths) = if rt {
            ("hardware ray queries", shaders::LIGHTMAP_RT, 4, 1 << 22)
        } else {
            ("compute BVH", shaders::LIGHTMAP_BVH, 1, 1 << 18)
        };
        let mut settings = Settings::new(inputs);
        settings.casters = atlas.casters as u32;
        let Settings { rays, passes, .. } = settings;
        info!("GI: {backend}, {rays} paths/texel, {BOUNCES} bounces, {passes} denoising passes");
        let groups = device.limits().max_compute_workgroups_per_dimension as usize;
        let texels = (paths / rays as usize).min(groups);
        let samples_per_tile = pitch(passes).pow(2) as usize;

        let init = |label, contents: &[u8], usage| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let buffer = |label, size: usize, usage| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = BufferUsages::STORAGE;
        let written = storage | BufferUsages::COPY_DST;
        let batch_bytes = tiles * samples_per_tile * TEXEL_BYTES;
        let triangles = init(
            "GI triangles",
            bytemuck::cast_slice(&atlas.triangles),
            if rt {
                storage | BufferUsages::BLAS_INPUT
            } else {
                storage
            },
        );
        let normals = init("GI normals", bytemuck::cast_slice(&atlas.normals), storage);
        let emission = init(
            "GI emission",
            bytemuck::cast_slice(&atlas.emission),
            storage,
        );
        let order = init(
            "GI path order",
            bytemuck::cast_slice(&path_order(rays)),
            storage,
        );
        // a buffer can't be empty
        let none = [[0.0; 8]];
        let lights = if inputs.lights.is_empty() {
            &none[..]
        } else {
            &inputs.lights
        };
        let count = lights.len();
        let lights = init("GI lights", bytemuck::cast_slice(lights), storage);
        let grid = init(
            "GI light grid",
            bytemuck::cast_slice(&lamps::grid(&inputs.lights)),
            storage,
        );
        let masks = buffer("GI light masks", count * 4, storage);
        let uniform = init(
            "GI settings",
            bytemuck::bytes_of(&settings),
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        let samples = buffer("GI surface samples", batch_bytes, written);
        let covered = buffer("GI covered texels", texels * 4, written);
        let radiance = ["GI radiance", "GI denoised radiance"]
            .map(|label| buffer(label, batch_bytes, storage));
        let direct = buffer("GI direct light", batch_bytes, storage);
        let output = device.create_texture(&TextureDescriptor {
            label: Some("GI atlas"),
            size: Extent3d {
                width: WIDTH,
                height: atlas.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            // the shader packs four half floats into two words
            format: TextureFormat::Rg32Uint,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = output.create_view(&Default::default());
        let scene = Scene::build(device, queue, atlas, &triangles, rt);

        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("GI lightmapper"),
            source: ShaderSource::Wgsl([source, shaders::LIGHTMAP].join("\n").into()),
        });
        let pipeline = |name| {
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(name),
                layout: None,
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let trace = Pass::new(
            device,
            &pipeline("trace"),
            &[
                entry(0, scene.binding()),
                entry(1, triangles.as_entire_binding()),
                entry(2, samples.as_entire_binding()),
                entry(3, uniform.as_entire_binding()),
                entry(4, radiance[0].as_entire_binding()),
                entry(6, covered.as_entire_binding()),
                entry(7, order.as_entire_binding()),
                entry(9, emission.as_entire_binding()),
                entry(10, lights.as_entire_binding()),
                entry(11, grid.as_entire_binding()),
                entry(12, masks.as_entire_binding()),
                entry(13, direct.as_entire_binding()),
                entry(14, normals.as_entire_binding()),
            ],
        );
        if !inputs.lights.is_empty() {
            let mut entries = vec![
                entry(0, scene.binding()),
                entry(3, uniform.as_entire_binding()),
                entry(9, emission.as_entire_binding()),
                entry(10, lights.as_entire_binding()),
                entry(12, masks.as_entire_binding()),
            ];
            // only the BVH's intersect() reads the triangles
            if !rt {
                entries.push(entry(1, triangles.as_entire_binding()));
            }
            let pass = Pass::new(device, &pipeline("lamp_masks"), &entries);
            let mut encoder = device.create_command_encoder(&Default::default());
            pass.dispatch(
                &mut encoder.begin_compute_pass(&Default::default()),
                count as u32,
                1,
            );
            queue.submit([encoder.finish()]);
        }
        // the passes take turns between the two radiance buffers
        let passes = passes as usize;
        let smooth_pipeline = pipeline("denoise_intermediate");
        let smooth = (0..passes - 1)
            .map(|i| {
                Pass::new(
                    device,
                    &smooth_pipeline,
                    &[
                        entry(2, samples.as_entire_binding()),
                        entry(3, uniform.as_entire_binding()),
                        entry(4, radiance[i % 2].as_entire_binding()),
                        entry(8, radiance[(i + 1) % 2].as_entire_binding()),
                    ],
                )
            })
            .collect();
        let finish = Pass::new(
            device,
            &pipeline("denoise"),
            &[
                entry(2, samples.as_entire_binding()),
                entry(13, direct.as_entire_binding()),
                entry(3, uniform.as_entire_binding()),
                entry(4, radiance[(passes - 1) % 2].as_entire_binding()),
                entry(5, BindingResource::TextureView(&view)),
            ],
        );
        Self {
            tiles,
            samples_per_tile,
            texels,
            settings,
            uniform,
            samples,
            covered,
            trace,
            smooth,
            finish,
            output,
        }
    }

    /// Queues the samples of the tiles from `first` on. The queue writes them after all earlier submissions, so the
    /// buffers need no waiting for.
    fn load(&mut self, queue: &Queue, first: usize, tiles: &[Vec<Sample>]) {
        self.settings.first_tile = first as u32;
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&self.settings));
        for (i, tile) in tiles.iter().enumerate() {
            let offset = i * self.samples_per_tile * TEXEL_BYTES;
            queue.write_buffer(&self.samples, offset as u64, bytemuck::cast_slice(tile));
        }
    }

    /// Traces `texels`, then denoises the loaded tiles if `finished` (how many there are) says these were the last.
    fn submit(
        &self,
        Gpu(device, queue): &Gpu,
        texels: &[u32],
        finished: Option<usize>,
    ) -> SubmissionIndex {
        queue.write_buffer(&self.covered, 0, bytemuck::cast_slice(texels));
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut pass = encoder.begin_compute_pass(&Default::default());
        self.trace.dispatch(&mut pass, texels.len() as u32, 1);
        if let Some(tiles) = finished {
            let tiles = tiles as u32;
            for smooth in &self.smooth {
                let groups = (self.samples_per_tile as u32).div_ceil(GROUP);
                smooth.dispatch(&mut pass, groups, tiles);
            }
            self.finish
                .dispatch(&mut pass, tiles * TILE * TILE / GROUP, 1);
        }
        drop(pass);
        queue.submit([encoder.finish()])
    }
}

/// The render device and its queue.
#[derive(Clone)]
pub(super) struct Gpu(pub Device, pub RenderQueue);

impl Gpu {
    /// The atlas's texels, four half floats each.
    pub fn bake(
        &self,
        atlas: &Atlas,
        inputs: &Inputs,
        control: &Control,
    ) -> Result<Vec<u8>, String> {
        let mut batch = Batch::new(self, atlas, inputs);
        // submissions, and the tiles done after each
        let mut pending = VecDeque::with_capacity(IN_FLIGHT);
        for first in (0..atlas.tiles()).step_by(batch.tiles) {
            control.ready()?;
            let end = (first + batch.tiles).min(atlas.tiles());
            let tiles: Vec<_> = (first..end)
                .into_par_iter()
                .map(|tile| atlas.raster(tile, inputs.denoise_passes))
                .collect();
            let covered: Vec<_> = tiles
                .iter()
                .flatten()
                .enumerate()
                .filter_map(|(i, &[_, chart, ..])| (chart != 0).then_some(i as u32))
                .collect();
            if covered.is_empty() {
                continue;
            }
            batch.load(&self.1, first, &tiles);
            let mut chunks = covered.chunks(batch.texels).peekable();
            while let Some(texels) = chunks.next() {
                control.ready()?;
                if pending.len() == IN_FLIGHT
                    && let Some((submission, done)) = pending.pop_front()
                {
                    self.wait(submission)?;
                    control.done.store(done as u32, Ordering::Relaxed);
                }
                let last = chunks.peek().is_none();
                let submission = batch.submit(self, texels, last.then_some(tiles.len()));
                pending.push_back((submission, if last { end } else { first }));
            }
        }
        let pixels = self.read(&batch.output, control)?;
        control.done.store(atlas.tiles() as u32, Ordering::Relaxed);
        Ok(pixels)
    }

    fn wait(&self, submission: SubmissionIndex) -> Result<(), String> {
        self.0
            .poll(PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The atlas texture's contents, in slices of rows to bound the transfer memory. Its rows are already aligned for
    /// copies.
    fn read(&self, texture: &Texture, control: &Control) -> Result<Vec<u8>, String> {
        let Self(device, queue) = self;
        let row = WIDTH * 8;
        let rows = texture.height().min(READBACK_ROWS);
        let mut pixels = Vec::with_capacity(row as usize * texture.height() as usize);
        let staging = device.create_buffer(&BufferDescriptor {
            label: Some("GI atlas readback"),
            size: u64::from(row) * u64::from(rows),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for y in (0..texture.height()).step_by(rows as usize) {
            control.ready()?;
            let height = rows.min(texture.height() - y);
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: Origin3d { x: 0, y, z: 0 },
                    aspect: TextureAspect::All,
                },
                TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: None,
                    },
                },
                Extent3d {
                    width: WIDTH,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            let submission = queue.submit([encoder.finish()]);
            let slice = staging.slice(..u64::from(height) * u64::from(row));
            let (send, receive) = std::sync::mpsc::channel();
            slice.map_async(MapMode::Read, move |result| {
                let _ = send.send(result);
            });
            self.wait(submission)?;
            receive
                .recv()
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            pixels.extend_from_slice(&slice.get_mapped_range().map_err(|e| e.to_string())?);
            staging.unmap();
        }
        Ok(pixels)
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2 as UP;

    use bevy::{
        math::Affine3A,
        mesh::{Indices, PrimitiveTopology},
        prelude::*,
        tasks::block_on,
    };

    use super::*;
    use crate::render::{
        gi::{
            DENOISE_PASSES, GI_RAYS,
            atlas::{pitch, tests::panel},
            geometry::{Surface, emitter},
            inputs::GpuLight,
        },
        sky::SunAngles,
    };

    /// A Vulkan device with `features` (ray queries are optional, as in Bevy), if the adapter has them.
    fn gpu(features: Features) -> Option<Gpu> {
        let mut desc = InstanceDescriptor::new_without_display_handle();
        desc.backends = Backends::VULKAN;
        let adapter = block_on(Instance::new(desc).request_adapter(&default())).unwrap();
        if !adapter.features().contains(features) {
            return None;
        }
        eprintln!("{features:?} on {}", adapter.get_info().name);
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
            required_features: features,
            required_limits: adapter.limits(),
            // SAFETY: the adapter supports them
            experimental_features: unsafe { ExperimentalFeatures::enabled() },
            ..default()
        }))
        .unwrap();
        Some(Gpu(device, RenderQueue::new(queue)))
    }

    fn inputs(elevation: f32, rays: u32, denoise_passes: u32, emissive_strength: f32) -> Inputs {
        Inputs {
            sun: SunAngles {
                elevation,
                ..SunAngles::DEFAULT
            },
            rays,
            denoise_passes,
            emissive_strength,
            low_emissive_strength: 10.0,
            spot_angle: 110.0,
            point_light_strength: 40_000.0,
            spot_light_strength: 40_000.0,
            point_light_radius: 0.4,
            lights: Default::default(),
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
        let gpu = gpu(Features::EXPERIMENTAL_RAY_QUERY).unwrap();
        eprintln!(
            "{} triangles, {} tiles",
            atlas.triangles.len(),
            atlas.tiles()
        );
        for rays in GI_RAYS {
            let start = std::time::Instant::now();
            let work = Control::default();
            let pixels = gpu
                .bake(
                    &atlas,
                    &inputs(SunAngles::DEFAULT.elevation, rays, 1, 0.0),
                    &work,
                )
                .unwrap();
            let elapsed = start.elapsed().as_secs_f32();
            let sum: f64 = pixels
                .as_chunks::<8>()
                .0
                .iter()
                .map(|p| half::f16::from_le_bytes([p[0], p[1]]).to_f64())
                .sum();
            eprintln!(
                "{rays} samples: {elapsed:.3}s, red sum {sum:.0}, CRC {:08x}",
                crc32fast::hash(&pixels)
            );
            assert!(sum.is_finite() && sum > 0.);
            assert_eq!(work.done.load(Ordering::Relaxed) as usize, atlas.tiles());
        }
    }

    #[test]
    #[ignore = "requires a Vulkan device"]
    fn gpu_blocks_sky_behind_thin_walls() {
        let (atlas, _) = Atlas::build(
            vec![
                panel(0., 2., true),
                panel(0.01, 20., false),
                panel(0.02, 2., true),
            ],
            WIDTH,
        )
        .unwrap();
        for features in [Features::empty(), Features::EXPERIMENTAL_RAY_QUERY] {
            let Some(gpu) = gpu(features) else { continue };
            check_emission(&gpu);
            check_lights(&gpu);
            for passes in 1..=DENOISE_PASSES {
                let pixels = gpu
                    .bake(&atlas, &inputs(UP, 256, passes, 0.0), &Control::default())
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

    /// A lamp a metre above the receiver adds its own light, unless a panel is between or a spot points away.
    fn check_lights(gpu: &Gpu) {
        let texel = |shade: f32, light: Option<GpuLight>| {
            let surfaces = vec![panel(0., 2., true), panel(shade, 2., false)];
            let (atlas, _) = Atlas::build(surfaces, WIDTH).unwrap();
            let inputs = Inputs {
                lights: light.into_iter().collect(),
                ..inputs(-UP, 256, 1, 100.)
            };
            let bytes = gpu.bake(&atlas, &inputs, &Control::default()).unwrap();
            let offset = (4 * WIDTH as usize + 4) * 8;
            half::f16::from_le_bytes([bytes[offset], bytes[offset + 1]]).to_f32()
        };
        // over the panel out of the way below, white, a metre above the texel
        let (atlas, _) = Atlas::build(vec![panel(0., 2., true)], WIDTH).unwrap();
        let sample = atlas.raster(0, 1)[4 * pitch(1) as usize + 4 + pitch(1) as usize + 1];
        let t = atlas.triangles[sample[0] as usize];
        let (u, v) = (f32::from_bits(sample[2]), f32::from_bits(sample[3]));
        let [x, z] = [0, 2].map(|i| t[0][i] + (t[1][i] - t[0][i]) * u + (t[2][i] - t[0][i]) * v);
        let lamp = |axis: f32| Some([x, 1., z, axis, 1., 1., 1., 0.]);
        let dark = texel(-1., None);
        for axis in [0., -1.] {
            assert!(texel(-1., lamp(axis)) > dark + 36_000., "lit, axis {axis}");
        }
        assert!(texel(-1., lamp(1.)) < dark + 1., "a spot shining up");
        // half inside the receiver: the part above it still lights it in full
        let low = Some([x, 0.1, z, 0., 1., 1., 1., 0.]);
        assert!(
            texel(-1., low) > dark + 36_000.,
            "lit by a lamp in the floor"
        );
        assert!(texel(0.5, lamp(0.)) < dark + 1., "behind a panel");
    }

    fn check_emission(gpu: &Gpu) {
        // Look up from the receiver at the back of a large panel.
        let bake = |mode: f32, strength: f32| {
            let mut lamp = panel(0.01, 20., false);
            lamp.emission = vec4(1., 0.25, 0., mode);
            let (atlas, _) = Atlas::build(vec![panel(0., 2., true), lamp], WIDTH).unwrap();
            let bytes = gpu
                .bake(&atlas, &inputs(-UP, 256, 1, strength), &Control::default())
                .unwrap();
            let offset = (4 * WIDTH as usize + 4) * 8;
            let pixel: [f32; 4] = std::array::from_fn(|i| {
                let j = offset + 2 * i;
                half::f16::from_le_bytes([bytes[j], bytes[j + 1]]).to_f32()
            });
            (pixel, atlas.checksum)
        };
        let (dark, key) = bake(emitter::FRONT, 100.);
        assert_eq!(dark, [0.; 4]);
        let (lit, lit_key) = bake(emitter::BOTH, 100.);
        assert_ne!(key, lit_key);
        assert_eq!(lit, [100., 25., 0., 0.]);
        assert_eq!(bake(emitter::BOTH, 200.).0, [200., 50., 0., 0.]);
        assert_eq!(bake(emitter::BOTH, 0.).0, dark);
        // the low level has its own strength, whatever the high one is
        assert_eq!(
            bake(emitter::BOTH + emitter::LOW, 200.).0,
            [10., 2.5, 0., 0.]
        );
        let (through, _) = bake(emitter::THROUGH, 100.);
        assert!(through[0] > 100. && through[2] > 0.);
        assert_eq!(through[3], 1.);
    }
}
