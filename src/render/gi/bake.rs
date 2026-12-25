//! Pipeline CPU rasterisation and GPU tracing on the render queue. Submit only
//! covered texels, filter into the final HDR texture and read it back once for
//! the cache and Bevy. Limit queued work so rendering and cancellation can run.

use super::{
    atlas::{Atlas, TILE, WIDTH, pitch},
    trace::Scene,
};
use bevy::{
    light::light_consts::lux,
    prelude::{Vec3, info},
    render::renderer::RenderQueue,
};
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use wgpu::{util::DeviceExt, *};

const LIGHTMAP: &str = include_str!("../../shaders/lightmap.wgsl");
const RT: &str = include_str!("../../shaders/lightmap_rt.wgsl");
const BVH: &str = include_str!("../../shaders/lightmap_bvh.wgsl");
const IN_FLIGHT: usize = 3;
const GROUP: usize = 64;
const BOUNCES: u32 = 2;

/// Sort neighbouring directions together for traversal.
fn path_order(rays: u32) -> Vec<u32> {
    let mut order: Vec<_> = (0..rays).collect();
    let bands = ((rays as f32 / GROUP as f32).sqrt().round() as u32).max(1);
    order.sort_by_cached_key(|&i| {
        let band = i * bands / rays;
        let turn = (i as f32 * 0.618033989).fract();
        (band, turn.to_bits())
    });
    order
}

impl Control {
    fn ready(&self) -> Result<(), String> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("GI cancelled".into());
            }
            if !self.paused.load(Ordering::Relaxed) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
}

fn wait(device: &Device, submission: SubmissionIndex) -> Result<(), String> {
    device
        .poll(PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[derive(Default)]
pub(super) struct Control {
    pub cancel: AtomicBool,
    pub paused: AtomicBool,
    pub done: AtomicU32,
}

#[derive(Clone)]
pub(super) struct Gpu(pub Device, pub RenderQueue);

impl Gpu {
    pub fn bake(
        &self,
        atlas: &Atlas,
        sun: Vec3,
        rays: u32,
        passes: u32,
        emissive_strength: f32,
        work: &Control,
    ) -> Result<Vec<u8>, String> {
        let Self(device, queue) = self;
        let rt = device.features().contains(Features::EXPERIMENTAL_RAY_QUERY);
        let batch = if rt { 4 } else { 1 };
        let pixels = pitch(passes).pow(2) as usize;
        // Bound each submission so rendering can share the GPU.
        let path_budget = if rt { 4_194_304 } else { 262_144 };
        // Each covered texel dispatches one workgroup.
        let max_groups = device.limits().max_compute_workgroups_per_dimension as usize;
        let chunk = (path_budget / rays as usize).min(max_groups);
        let backend = if rt {
            "hardware ray queries"
        } else {
            "compute BVH"
        };
        info!("GI: {backend}, {rays} paths/texel, {BOUNCES} bounces, {passes} denoising passes");
        let storage = BufferUsages::STORAGE;
        let init = |label, contents, usage| {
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
        let vertices = init(
            "GI triangles",
            bytemuck::cast_slice(&atlas.triangles),
            if rt {
                storage | BufferUsages::BLAS_INPUT
            } else {
                storage
            },
        );
        let emission = init(
            "GI emission",
            bytemuck::cast_slice(&atlas.emission),
            storage,
        );
        let scene = Scene::build(device, queue, atlas, &vertices, rt);
        let raw = lux::RAW_SUNLIGHT / std::f32::consts::PI;
        let height = sun.y.max(0.0);
        let direct = if height > 0.0 {
            raw * (-Vec3::new(0.06, 0.1, 0.2) / height.max(0.05)).exp()
        } else {
            Vec3::ZERO
        };
        let sky = 0.15 * raw * height.sqrt() + 1.0;
        let mut params = [
            sun.x,
            sun.y,
            sun.z,
            f32::from_bits(rays),
            direct.x,
            direct.y,
            direct.z,
            sky,
            f32::from_bits(BOUNCES),
            f32::from_bits(passes),
            0.0,
            emissive_strength,
        ];
        let uniform = init(
            "GI settings",
            bytemuck::cast_slice(&params),
            BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        );
        let samples = buffer(
            "GI surface samples",
            batch * pixels * 16,
            storage | BufferUsages::COPY_DST,
        );
        let radiance = buffer("GI radiance", batch * pixels * 16, storage);
        let order = init(
            "GI sample order",
            bytemuck::cast_slice(&path_order(rays)),
            storage,
        );
        let occupied = buffer(
            "GI occupied texels",
            chunk * 4,
            storage | BufferUsages::COPY_DST,
        );
        let output = device.create_texture(&TextureDescriptor {
            label: Some("GI filtered atlas"),
            size: Extent3d {
                width: WIDTH,
                height: atlas.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            // The shader packs four half floats into two words.
            format: TextureFormat::Rg32Uint,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = output.create_view(&Default::default());
        let source = [if rt { RT } else { BVH }, LIGHTMAP].join("\n");
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("GI lightmapper"),
            source: ShaderSource::Wgsl(source.into()),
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
        let trace = pipeline("trace");
        let filter = pipeline("denoise");
        fn entry(binding: u32, resource: BindingResource<'_>) -> BindGroupEntry<'_> {
            BindGroupEntry { binding, resource }
        }
        let trace_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("GI trace"),
            layout: &trace.get_bind_group_layout(0),
            entries: &[
                entry(0, scene.binding()),
                entry(1, vertices.as_entire_binding()),
                entry(2, samples.as_entire_binding()),
                entry(3, uniform.as_entire_binding()),
                entry(4, radiance.as_entire_binding()),
                entry(6, occupied.as_entire_binding()),
                entry(7, order.as_entire_binding()),
                entry(9, emission.as_entire_binding()),
            ],
        });
        // Alternate full-precision buffers until the final pass packs the
        // atlas. The one-pass path needs neither scratch nor an extra dispatch.
        let intermediate = (passes > 1).then(|| {
            let smooth = pipeline("denoise_intermediate");
            let scratch = buffer("GI filter scratch", batch * pixels * 16, storage);
            let bind = |input: &Buffer, output: &Buffer| {
                device.create_bind_group(&BindGroupDescriptor {
                    label: Some("GI intermediate filter"),
                    layout: &smooth.get_bind_group_layout(0),
                    entries: &[
                        entry(2, samples.as_entire_binding()),
                        entry(3, uniform.as_entire_binding()),
                        entry(4, input.as_entire_binding()),
                        entry(8, output.as_entire_binding()),
                    ],
                })
            };
            let groups = [bind(&radiance, &scratch), bind(&scratch, &radiance)];
            (smooth, groups, scratch)
        });
        let final_input = match &intermediate {
            Some((_, _, scratch)) if passes % 2 == 0 => scratch,
            _ => &radiance,
        };
        let filter_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("GI filter"),
            layout: &filter.get_bind_group_layout(0),
            entries: &[
                entry(2, samples.as_entire_binding()),
                entry(3, uniform.as_entire_binding()),
                entry(4, final_input.as_entire_binding()),
                entry(5, BindingResource::TextureView(&view)),
            ],
        });
        let mut pending = std::collections::VecDeque::with_capacity(IN_FLIGHT);
        let mut indices = Vec::with_capacity(batch * pixels);
        for first in (0..atlas.tiles()).step_by(batch) {
            work.ready()?;
            let end = (first + batch).min(atlas.tiles());
            let tiles: Vec<_> = (first..end)
                .into_par_iter()
                .map(|i| atlas.raster(i, passes))
                .collect();
            indices.clear();
            indices.extend(
                tiles
                    .iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(i, s)| (s[1] != 0).then_some(i as u32)),
            );
            if indices.is_empty() {
                continue;
            }

            // Queue writes precede the next submit, after all earlier batches.
            // Reuse the scratch buffers without mapping them or waiting on the CPU.
            params[10] = f32::from_bits(first as u32);
            queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&params));
            for (i, tile) in tiles.iter().enumerate() {
                queue.write_buffer(
                    &samples,
                    (i * pixels * 16) as u64,
                    bytemuck::cast_slice(tile),
                );
            }
            let mut chunks = indices.chunks(chunk).peekable();
            while let Some(ids) = chunks.next() {
                work.ready()?;
                if pending.len() == IN_FLIGHT {
                    let (submission, done) = pending.pop_front().unwrap();
                    wait(device, submission)?;
                    work.done.store(done, Ordering::Relaxed);
                }
                queue.write_buffer(&occupied, 0, bytemuck::cast_slice(ids));
                let last = chunks.peek().is_none();
                let mut encoder = device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&trace);
                    pass.set_bind_group(0, &trace_group, &[]);
                    pass.dispatch_workgroups(ids.len() as u32, 1, 1);
                    if last {
                        if let Some((smooth, groups, _)) = &intermediate {
                            pass.set_pipeline(smooth);
                            for step in 0..passes - 1 {
                                pass.set_bind_group(0, &groups[step as usize % 2], &[]);
                                pass.dispatch_workgroups(
                                    pixels.div_ceil(GROUP) as u32,
                                    (end - first) as u32,
                                    1,
                                );
                            }
                        }
                        pass.set_pipeline(&filter);
                        pass.set_bind_group(0, &filter_group, &[]);
                        pass.dispatch_workgroups(
                            (end - first) as u32 * TILE * TILE / GROUP as u32,
                            1,
                            1,
                        );
                    }
                }
                let submission = queue.submit([encoder.finish()]);
                pending.push_back((submission, if last { end as u32 } else { first as u32 }));
            }
        }
        // The first copy follows all dispatches on the same queue.
        let pixels = self.readback(&output, work)?;
        work.done.store(atlas.tiles() as u32, Ordering::Relaxed);
        Ok(pixels)
    }

    /// Keep transfer memory bounded during readback. A row is
    /// already aligned for texture copies (8192 RGBA16F texels).
    fn readback(&self, texture: &Texture, work: &Control) -> Result<Vec<u8>, String> {
        let Self(device, queue) = self;
        let pitch = WIDTH * 8;
        let rows = texture.height().min(1024);
        let mut pixels = Vec::with_capacity(pitch as usize * texture.height() as usize);
        let staging = device.create_buffer(&BufferDescriptor {
            label: Some("GI atlas readback"),
            size: u64::from(pitch) * u64::from(rows),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for y in (0..texture.height()).step_by(rows as usize) {
            work.ready()?;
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
                        bytes_per_row: Some(pitch),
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
            let slice = staging.slice(..u64::from(height) * u64::from(pitch));
            let (send, recv) = std::sync::mpsc::channel();
            slice.map_async(MapMode::Read, move |r| {
                let _ = send.send(r);
            });
            wait(device, submission)?;
            recv.recv()
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            pixels.extend_from_slice(&slice.get_mapped_range().map_err(|e| e.to_string())?);
            staging.unmap();
        }
        Ok(pixels)
    }
}
