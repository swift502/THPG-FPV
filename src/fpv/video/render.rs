//! Draws the video feed in the render world: the signal, a new one per field or frame, then the picture onto the view
//! (`video.wesl`).

use std::sync::Arc;

use bevy::{
    anti_alias::contrast_adaptive_sharpening::cas,
    core_pipeline::{Core3d, Core3dSystems, FullscreenShader, tonemapping::tonemapping},
    platform::collections::HashMap,
    prelude::*,
    render::{
        Extract, ExtractSchedule, RenderApp, RenderStartup,
        diagnostic::RecordDiagnostics,
        render_resource::{
            BindGroupEntries, BindGroupLayout, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            Buffer, BufferDescriptor, BufferUsages, CachedRenderPipelineId, ColorTargetState,
            ColorWrites, Extent3d, FilterMode, FragmentState, Operations, Origin3d, PipelineCache,
            RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline,
            RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages,
            ShaderType, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
            TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
            TextureView, TextureViewDescriptor,
            binding_types::{sampler, texture_2d, uniform_buffer},
            encase::UniformBuffer,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::ViewTarget,
    },
};

use super::{
    VideoInput, active_lines,
    osd::{CHAR_HEIGHT, CHIP_WIDTH, OsdChip, OsdImage},
    osd_rows,
};
use crate::{
    fpv::{VIDEO_DIGITAL, VIDEO_FEED_NOISE, VIDEO_FEED_RESOLUTION, VIDEO_PAL, VideoFeed},
    shaders,
};

/// Analog with the resolution effect: the signal's pixels per sample and field line, each way.
const UP: u32 = 2;

pub(super) fn plugin(app: &mut App) {
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render_app
        .add_systems(RenderStartup, setup)
        .add_systems(ExtractSchedule, extract)
        .add_systems(
            Core3d,
            render
                .in_set(Core3dSystems::PostProcess)
                .after(tonemapping)
                // CAS follows FXAA and SMAA. Keep the OSD and video grain out of sharpening.
                .after(cas),
        );
}

fn extract(mut commands: Commands, input: Extract<Option<Res<VideoInput>>>) {
    if let Some(input) = input.as_deref() {
        commands.insert_resource(input.clone());
    }
}

/// The shader's uniforms; the same order as `Params` in `video.wesl`.
#[derive(ShaderType, Default, Clone, Copy)]
struct Params {
    rect: Vec4,
    interf: Vec4,
    upset: Vec4,
    raster: Vec2,
    k: Vec2,
    digital: Vec2,
    rows: Vec2,
    tex_size: Vec2,
    target_size: Vec2,
    noise: f32,
    res: f32,
    osd_in: f32,
    pic_aspect: f32,
    scene_aspect: f32,
    zoom: f32,
    direct: f32,
    luma_cycles: f32,
    chroma_cycles: f32,
    subcarrier: f32,
    sharpen: f32,
    parity: f32,
    roll: f32,
    seed: f32,
    active_lines: f32,
    total_lines: f32,
    blocks: f32,
    softness: f32,
    osd_lines: f32,
    osd_aspect: f32,
    samples: f32,
}

/// A texture the passes draw into or read.
struct Target {
    texture: Texture,
    view: TextureView,
    size: UVec2,
}

impl Target {
    fn new(device: &RenderDevice, label: &'static str, size: UVec2, usage: TextureUsages) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: usage | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        Self {
            texture,
            view,
            size,
        }
    }

    /// The target in `slot`, (re)created at `size` unless it has that size.
    fn ensure<'a>(
        slot: &'a mut Option<Self>,
        device: &RenderDevice,
        label: &'static str,
        size: UVec2,
        usage: TextureUsages,
    ) -> &'a Self {
        if slot.as_ref().is_none_or(|t| t.size != size) {
            *slot = Some(Self::new(device, label, size, usage));
        }
        slot.as_ref().expect("target")
    }

    /// An uploaded texture in `slot`, sized to `size` and filled with `pixels` (RGBA).
    fn upload<'a>(
        slot: &'a mut Option<Self>,
        device: &RenderDevice,
        queue: &RenderQueue,
        label: &'static str,
        size: UVec2,
        pixels: &[u8],
    ) -> &'a Self {
        let target = Self::ensure(slot, device, label, size, TextureUsages::COPY_DST);
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            pixels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.x * 4),
                rows_per_image: None,
            },
            Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
        );
        target
    }
}

/// The signal's pipelines ([`Video::signal_pipelines`]), by entry point: an analog
/// field, a digital frame, the camera's sensor, the link's noise.
const SIGNAL_ENTRY_POINTS: [&str; 4] = ["fs_analog", "fs_digital", "fs_sensor", "fs_noise"];
const ANALOG: usize = 0;
const DIGITAL: usize = 1;
const SENSOR: usize = 2;
const NOISE: usize = 3;

/// Uniforms, one buffer a pass.
struct ParamBuffers {
    noise: Buffer,
    sensor: Buffer,
    signal: Buffer,
    present: Buffer,
    tryp: Buffer,
}

#[derive(Resource)]
struct Video {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    shader: Handle<Shader>,
    fullscreen: FullscreenShader,
    signal_pipelines: [CachedRenderPipelineId; 4],
    /// `fs_present` and `fs_tryp`, which draw onto the view, by its format.
    view_pipelines: HashMap<TextureFormat, [CachedRenderPipelineId; 2]>,
    buffers: ParamBuffers,
    /// Bound in place of the textures a pass doesn't read.
    dummy: Target,
    /// The signal, ping-pong: `signal[cur]` is the latest, if `have`.
    signal: [Option<Target>; 2],
    cur: usize,
    have: bool,
    /// The field and flags `signal[cur]` was drawn for.
    field: u32,
    flags: u32,
    sensor: Option<Target>,
    noise: Option<Target>,
    /// The feed's per-line data (`VideoFeed::lines`).
    lines: Option<Target>,
    /// The OSD chip's picture, uploaded from `chip`.
    osd: Option<Target>,
    chip: Option<Arc<OsdChip>>,
    /// TRYP Digital's OSD, uploaded from `tryp_image`.
    tryp_osd: Option<Target>,
    tryp_image: Option<Arc<OsdImage>>,
}

fn setup(
    mut commands: Commands,
    device: Res<RenderDevice>,
    asset_server: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
    pipeline_cache: Res<PipelineCache>,
) {
    let filterable = || texture_2d(TextureSampleType::Float { filterable: true });
    let layout = BindGroupLayoutDescriptor::new(
        "video_bind_group_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                filterable(),
                filterable(),
                filterable(),
                filterable(),
                filterable(),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<Params>(false),
            ),
        ),
    );
    let sampler = device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });
    let shader: Handle<Shader> = asset_server.load(shaders::VIDEO);
    let signal_pipelines = SIGNAL_ENTRY_POINTS.map(|entry| {
        pipeline_cache.queue_render_pipeline(pipeline_descriptor(
            &layout,
            &shader,
            &fullscreen,
            entry,
            TextureFormat::Rgba8Unorm,
        ))
    });
    let buffer = || {
        device.create_buffer(&BufferDescriptor {
            label: Some("video_params"),
            size: Params::min_size().get(),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    commands.insert_resource(Video {
        layout,
        sampler,
        shader,
        fullscreen: fullscreen.clone(),
        signal_pipelines,
        view_pipelines: HashMap::default(),
        buffers: ParamBuffers {
            noise: buffer(),
            sensor: buffer(),
            signal: buffer(),
            present: buffer(),
            tryp: buffer(),
        },
        dummy: Target::new(&device, "video_dummy", UVec2::ONE, TextureUsages::empty()),
        signal: [None, None],
        cur: 0,
        have: false,
        field: 0,
        flags: 0,
        sensor: None,
        noise: None,
        lines: None,
        osd: None,
        chip: None,
        tryp_osd: None,
        tryp_image: None,
    });
}

fn pipeline_descriptor(
    layout: &BindGroupLayoutDescriptor,
    shader: &Handle<Shader>,
    fullscreen: &FullscreenShader,
    entry: &'static str,
    format: TextureFormat,
) -> RenderPipelineDescriptor {
    RenderPipelineDescriptor {
        label: Some(format!("video_{entry}").into()),
        layout: vec![layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.clone(),
            entry_point: Some(entry.into()),
            targets: vec![Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    }
}

/// The textures a pass reads, in `video.wesl`'s bindings; the dummy for the others.
#[derive(Default)]
struct Inputs<'a> {
    scene: Option<&'a TextureView>,
    osd: Option<&'a TextureView>,
    lines: Option<&'a TextureView>,
    history: Option<&'a TextureView>,
    noise: Option<&'a TextureView>,
}

/// What every fullscreen pass binds.
struct Passes<'a> {
    device: &'a RenderDevice,
    queue: &'a RenderQueue,
    layout: &'a BindGroupLayout,
    sampler: &'a Sampler,
    dummy: &'a TextureView,
}

impl Passes<'_> {
    /// One fullscreen pass: writes `params` to `buffer`, binds `inputs` and draws into `target`.
    fn draw(
        &self,
        ctx: &mut RenderContext,
        pipeline: &RenderPipeline,
        buffer: &Buffer,
        params: &Params,
        inputs: Inputs,
        target: &TextureView,
    ) {
        let mut bytes = UniformBuffer::new(Vec::<u8>::new());
        bytes.write(params).expect("video params");
        self.queue.write_buffer(buffer, 0, bytes.as_ref());
        let [scene, osd, lines, history, noise] = [
            inputs.scene,
            inputs.osd,
            inputs.lines,
            inputs.history,
            inputs.noise,
        ]
        .map(|v| v.unwrap_or(self.dummy));
        let bind_group = self.device.create_bind_group(
            "video_bind_group",
            self.layout,
            &BindGroupEntries::sequential((
                scene,
                osd,
                lines,
                history,
                noise,
                self.sampler,
                buffer.as_entire_binding(),
            )),
        );
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("video"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &*bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Where the picture goes on a `screen`-sized view: the camera's aspect with black bars (the
/// resolution effect), or all of it. Returns the rectangle (x, y, width, height; y up), the
/// picture's aspect, and the aspect it is shown at.
fn picture_rect(feed: &VideoFeed, res: bool, screen: Vec2) -> (Vec4, f32, f32) {
    let mut rect = Vec4::new(0.0, 0.0, screen.x, screen.y);
    let mut pic_aspect = screen.x / screen.y;
    let shown = if feed.display_aspect > 0.1 {
        feed.display_aspect
    } else if feed.picture_aspect > 0.1 {
        feed.picture_aspect
    } else {
        4.0 / 3.0
    };
    if res && feed.picture_aspect > 0.1 {
        pic_aspect = feed.picture_aspect;
        if screen.x / screen.y > shown {
            rect.z = screen.y * shown;
            rect.x = (screen.x - rect.z) * 0.5;
        } else {
            rect.w = screen.x / shown;
            rect.y = (screen.y - rect.w) * 0.5;
        }
    }
    (rect, pic_aspect, shown)
}

/// `value` unless it is at most `min`, else `default`.
fn above(value: f32, min: f32, default: f32) -> f32 {
    if value > min { value } else { default }
}

fn render(
    view: ViewQuery<&ViewTarget>,
    input: Option<Res<VideoInput>>,
    mut video: ResMut<Video>,
    pipeline_cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
) {
    let view_target = view.into_inner();
    let Some(frame) = input.as_ref().and_then(|i| i.frame.as_ref()) else {
        return;
    };
    let video = &mut *video;
    let format = view_target.main_texture_format();
    let [present_id, tryp_id] = *video.view_pipelines.entry(format).or_insert_with(|| {
        ["fs_present", "fs_tryp"].map(|entry| {
            pipeline_cache.queue_render_pipeline(pipeline_descriptor(
                &video.layout,
                &video.shader,
                &video.fullscreen,
                entry,
                format,
            ))
        })
    });
    let (Some(present), Some(tryp), Some(signal_pipelines)) = (
        pipeline_cache.get_render_pipeline(present_id),
        pipeline_cache.get_render_pipeline(tryp_id),
        video
            .signal_pipelines
            .iter()
            .map(|&id| pipeline_cache.get_render_pipeline(id))
            .collect::<Option<Vec<_>>>(),
    ) else {
        return;
    };
    let layout = pipeline_cache.get_bind_group_layout(&video.layout);
    let passes = Passes {
        device: &device,
        queue: &queue,
        layout: &layout,
        sampler: &video.sampler,
        dummy: &video.dummy.view,
    };

    let vf = &frame.feed;
    let flags = vf.flags;
    let noise = flags & VIDEO_FEED_NOISE != 0;
    let res = flags & VIDEO_FEED_RESOLUTION != 0;
    let lens_only = flags == 0;
    let mode = if vf.system == VIDEO_DIGITAL {
        DIGITAL
    } else {
        ANALOG
    };
    let osd_in = mode == ANALOG && frame.chip.is_some();
    let active = active_lines(vf);
    let total = if vf.system == VIDEO_PAL { 313 } else { 263 };
    let samples = if (1..=4096).contains(&vf.raster_width) {
        vf.raster_width
    } else {
        720
    };

    let size = view_target.main_texture().size();
    let screen = Vec2::new(size.width as f32, size.height as f32);
    let (rect, pic_aspect, shown) = picture_rect(vf, res, screen);
    // the signal's raster: an analog field, a digital frame, or the screen's pixels
    let raster = match (res, mode) {
        (true, ANALOG) => UVec2::new(vf.raster_width * UP, active * UP),
        (true, DIGITAL) => UVec2::new(vf.raster_width, vf.raster_height),
        _ => UVec2::new(rect.z as u32, rect.w as u32),
    }
    .max(UVec2::ONE);

    let usage = TextureUsages::RENDER_ATTACHMENT;
    if lens_only {
        video.have = false;
    } else if video
        .signal
        .iter()
        .any(|t| t.as_ref().is_none_or(|t| t.size != raster))
    {
        video.signal = [(); 2].map(|_| Some(Target::new(&device, "video_signal", raster, usage)));
        video.have = false;
    }

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "fpv_video");
    let post_process = view_target.post_process_write();
    let fresh = !video.have || vf.field != video.field || flags != video.flags;
    let hold = mode == DIGITAL && noise && vf.frozen != 0 && video.have;
    let zoom = if frame.zoom > 0.0 { frame.zoom } else { 1.0 };
    let scene_aspect = screen.x / screen.y;
    let luma_cycles = above(vf.luma_cycles, 1.0, 250.0);

    if !lens_only && fresh && !hold {
        if osd_in {
            let chip = frame.chip.as_ref().expect("osd_in");
            if !video.chip.as_ref().is_some_and(|c| Arc::ptr_eq(c, chip)) {
                let size = UVec2::new(CHIP_WIDTH as u32, chip.lines);
                Target::upload(
                    &mut video.osd,
                    &device,
                    &queue,
                    "video_osd",
                    size,
                    &chip.pixels,
                );
                video.chip = Some(chip.clone());
            }
        }
        let line_noise = noise && mode == ANALOG;
        if line_noise {
            let count = vf.line_count.clamp(1, 320);
            let lines = Target::upload(
                &mut video.lines,
                &device,
                &queue,
                "video_lines",
                UVec2::new(2, count),
                &vf.lines[..count as usize * 8],
            );
            // the link's noise at the signal's own samples and lines, once a field
            let size = UVec2::new(2 * samples, total);
            let target = Target::ensure(&mut video.noise, &device, "video_noise", size, usage);
            let params = Params {
                raster: size.as_vec2(),
                samples: samples as f32,
                seed: vf.seed,
                luma_cycles,
                ..default()
            };
            passes.draw(
                &mut ctx,
                signal_pipelines[NOISE],
                &video.buffers.noise,
                &params,
                Inputs {
                    lines: Some(&lines.view),
                    ..default()
                },
                &target.view,
            );
        }
        // the camera's sensor: the scene through the lens at the camera's own pixels
        let sensor = res && mode == ANALOG;
        let sensor_view = if sensor {
            let size = UVec2::new(raster.x * 4 / 3, 2 * active * UP);
            let target = Target::ensure(&mut video.sensor, &device, "video_sensor", size, usage);
            let params = Params {
                raster: size.as_vec2(),
                pic_aspect,
                scene_aspect,
                k: frame.k,
                zoom,
                ..default()
            };
            passes.draw(
                &mut ctx,
                signal_pipelines[SENSOR],
                &video.buffers.sensor,
                &params,
                Inputs {
                    scene: Some(post_process.source),
                    ..default()
                },
                &target.view,
            );
            Some(&target.view)
        } else {
            None
        };
        let next = if video.have { 1 - video.cur } else { video.cur };
        let params = Params {
            rect,
            interf: Vec4::from_array(vf.interference),
            upset: if noise {
                Vec4::new(
                    vf.chroma_boost,
                    vf.chroma_tint[0],
                    vf.chroma_tint[1],
                    vf.hue_sweep,
                )
            } else {
                Vec4::ZERO
            },
            raster: raster.as_vec2(),
            k: frame.k,
            digital: Vec2::new(
                if vf.raster_width > 0 {
                    vf.raster_width
                } else {
                    raster.x
                } as f32,
                if vf.raster_height > 0 {
                    vf.raster_height
                } else {
                    raster.y
                } as f32,
            ),
            noise: noise as u32 as f32,
            res: res as u32 as f32,
            osd_in: osd_in as u32 as f32,
            pic_aspect,
            scene_aspect,
            zoom,
            direct: sensor as u32 as f32,
            luma_cycles,
            chroma_cycles: above(vf.chroma_cycles, 1.0, 53.0),
            subcarrier: above(vf.subcarrier_cycles, 1.0, 188.5),
            sharpen: vf.sharpening,
            parity: (vf.field_parity & 1) as f32,
            roll: vf.roll,
            seed: vf.seed,
            active_lines: active as f32,
            total_lines: total as f32,
            blocks: vf.block_errors,
            softness: if noise { vf.softness } else { 0.0 },
            osd_lines: (CHAR_HEIGHT as u32 * osd_rows(vf)) as f32,
            osd_aspect: shown,
            samples: samples as f32,
            ..default()
        };
        let (lines, noise_view) = match (line_noise, &video.lines, &video.noise) {
            (true, Some(l), Some(n)) => (Some(&l.view), Some(&n.view)),
            _ => (None, None),
        };
        let [a, b] = &video.signal;
        let (target, history) = if next == 0 { (a, b) } else { (b, a) };
        passes.draw(
            &mut ctx,
            signal_pipelines[mode],
            &video.buffers.signal,
            &params,
            Inputs {
                scene: Some(sensor_view.unwrap_or(post_process.source)),
                osd: video.osd.as_ref().filter(|_| osd_in).map(|t| &t.view),
                lines,
                history: history.as_ref().map(|t| &t.view),
                noise: noise_view,
            },
            &target.as_ref().expect("signal").view,
        );
        video.cur = next;
        video.have = true;
        video.field = vf.field;
        video.flags = flags;
    }

    // With no link effects the picture fills the view. Sample the lens here, avoiding
    // an intermediate full-screen image and a round trip through 8-bit sRGB.
    let params = Params {
        direct: lens_only as u32 as f32,
        k: frame.k,
        zoom,
        pic_aspect,
        scene_aspect,
        rect,
        rows: Vec2::new(
            if res && mode == ANALOG {
                active as f32
            } else {
                0.0
            },
            (vf.field_parity & 1) as f32,
        ),
        tex_size: raster.as_vec2(),
        target_size: screen,
        ..default()
    };
    passes.draw(
        &mut ctx,
        present,
        &video.buffers.present,
        &params,
        Inputs {
            scene: if lens_only {
                Some(post_process.source)
            } else {
                video.signal[video.cur].as_ref().map(|t| &t.view)
            },
            ..default()
        },
        post_process.destination,
    );

    span.end(ctx.command_encoder());

    // TRYP Digital's goggles over the lens' picture, the OSD inside it
    let Some((image, time)) = &frame.tryp else {
        return;
    };
    if !video
        .tryp_image
        .as_ref()
        .is_some_and(|i| Arc::ptr_eq(i, image))
    {
        Target::upload(
            &mut video.tryp_osd,
            &device,
            &queue,
            "video_tryp_osd",
            image.size,
            &image.pixels,
        );
        video.tryp_image = Some(image.clone());
    }
    let span = diagnostics.time_span(ctx.command_encoder(), "fpv_tryp");
    let post_process = view_target.post_process_write();
    let params = Params {
        seed: *time,
        ..default()
    };
    passes.draw(
        &mut ctx,
        tryp,
        &video.buffers.tryp,
        &params,
        Inputs {
            scene: Some(post_process.source),
            osd: video.tryp_osd.as_ref().map(|t| &t.view),
            ..default()
        },
        post_process.destination,
    );
    span.end(ctx.command_encoder());
}
