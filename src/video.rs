//! libfpv's video feed and Betaflight OSD over the drone's camera, a port of libfpv's
//! `fpv_video_gl3.h`: the fisheye lens always, and with the effects on (libfpv's F8 > Camera) the
//! analog link's noise, the camera's resolution and aspect with black bars, digital breakup.
//!
//! A render system after tonemapping draws the signal into a ping-pong texture only when a new
//! field (analog) or frame (digital) arrives, so the feed runs at the link's rate, then scales it
//! onto the screen (`video.wesl`). An analog OSD goes into the signal, built here on the CPU from
//! the OSD grid and libfpv's OSD font as the OSD chip would; otherwise libfpv's OSD draw data is
//! drawn over the picture on the overlay camera, under the F8 overlay.
//!
//! The pause menu's Video effect picks the look: Off (lens and OSD only), TRYP Digital (the
//! goggles of the game TRYP, `fs_tryp`, with libfpv's OSD rasterised on the CPU and baked in) or
//! libfpv (its own effects, set in F8). F8's camera effects apply only in libfpv mode.

use std::sync::Arc;

use bevy::{
    anti_alias::{fxaa::fxaa, smaa::smaa},
    asset::embedded_asset,
    core_pipeline::{Core3d, Core3dSystems, FullscreenShader, tonemapping::tonemapping},
    platform::collections::HashMap,
    prelude::*,
    render::{
        Extract, ExtractSchedule, RenderApp, RenderStartup,
        render_resource::{
            BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, Buffer,
            BufferDescriptor, BufferUsages, CachedRenderPipelineId, ColorTargetState, ColorWrites,
            Extent3d, FilterMode, FragmentState, Operations, Origin3d, PipelineCache,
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
    window::PrimaryWindow,
};

use crate::{
    drone::{CamMode, Sim},
    fpv::{
        self, DrawLayer, OsdLayer, TEXTURE_OSD_FONT, VIDEO_DIGITAL, VIDEO_FEED_NOISE,
        VIDEO_FEED_OSD_IN_SIGNAL, VIDEO_FEED_RESOLUTION, VIDEO_PAL, VideoFeed,
    },
    menu::MenuState,
};

const SHADER: &str = "embedded://thpg_drone/video.wesl";
/// Analog with the resolution effect: the signal's pixels per sample and field line, each way.
const UP: u32 = 2;
const OSD_COLS: usize = 30;

pub fn plugin(app: &mut App) {
    embedded_asset!(app, "video.wesl");
    app.init_resource::<VideoInput>()
        .init_resource::<VideoEffect>()
        .add_systems(PostUpdate, update);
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
                .after(fxaa)
                .after(smaa),
        );
}

/// What the render world needs of this frame; `frame` is `None` outside drone mode.
#[derive(Resource, Clone, Default)]
struct VideoInput {
    frame: Option<VideoFrame>,
}

/// The drone camera's look, chosen in the menu. Every one keeps libfpv's fisheye lens (F8 >
/// Camera), which the camera's field of view is widened for.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum VideoEffect {
    /// The lens, the OSD over the picture.
    Off,
    /// Digital goggles (`fs_tryp`): smear, over-sharpening, colour fringes, grain, round
    /// vignette, with the OSD inside the picture.
    #[default]
    Tryp,
    /// libfpv's own video feed (F8 > Camera effects).
    Libfpv,
}

#[derive(Clone)]
struct VideoFrame {
    feed: VideoFeed,
    /// The lens: distortion k1, k2 and zoom.
    k: Vec2,
    zoom: f32,
    /// The OSD chip's picture, when the OSD goes into the signal.
    chip: Option<Arc<OsdChip>>,
    /// TRYP Digital: the OSD at half the window's size, and the time for the grain.
    tryp: Option<(Arc<OsdImage>, f32)>,
}

/// The OSD rasterised by libfpv, RGBA.
struct OsdImage {
    size: UVec2,
    pixels: Vec<u8>,
}

/// What the current TRYP Digital OSD was drawn from: grid, size, style, rows, font revision.
#[derive(Default)]
struct OsdImageSource {
    key: (Vec<u8>, UVec2, u32, u32, u32),
    image: Option<Arc<OsdImage>>,
}

/// 360 font pixels by `lines` (18 a row), RGBA.
struct OsdChip {
    lines: u32,
    pixels: Vec<u8>,
}

/// Which grid, row count and font revision the current chip picture was built from.
#[derive(Default)]
struct ChipSource {
    grid: Vec<u8>,
    rows: u32,
    font: u32,
    chip: Option<Arc<OsdChip>>,
}

fn active_lines(feed: &VideoFeed) -> u32 {
    if feed.system == VIDEO_PAL { 288 } else { 240 }
}

/// The OSD chip's rows: NTSC's 240 field lines show 13 when Betaflight's video system is NTSC,
/// else all 16 (scaled to fit); PAL shows 16.
fn osd_rows(feed: &VideoFeed) -> u32 {
    match feed.osd_rows {
        0 if active_lines(feed) >= 288 => 16,
        0 => 13,
        n if n < 16 => 13,
        _ => 16,
    }
}

fn osd_in_signal(feed: &VideoFeed) -> bool {
    feed.flags != 0 && feed.system != VIDEO_DIGITAL && feed.flags & VIDEO_FEED_OSD_IN_SIGNAL != 0
}

/// The OSD chip's picture (MAX7456): Betaflight's grid of 12 x 18 font pixels.
fn build_chip(grid: &[u8], rows: u32, font_width: u32, font: &[u8]) -> OsdChip {
    let lines = rows * 18;
    let mut pixels = vec![0; 360 * lines as usize * 4];
    for r in 0..rows as usize {
        for c in 0..OSD_COLS {
            let g = grid[r * OSD_COLS + c] as usize;
            if g == 0 || g == b' ' as usize {
                continue;
            }
            for y in 0..18 {
                let src = (((g / 16) * 18 + y) * font_width as usize + (g % 16) * 12) * 4;
                let dst = ((r * 18 + y) * 360 + c * 12) * 4;
                if let Some(row) = font.get(src..src + 48) {
                    pixels[dst..dst + 48].copy_from_slice(row);
                }
            }
        }
    }
    OsdChip { lines, pixels }
}

/// Fills [`VideoInput`] from the drone's frame and draws the OSD over the picture when it isn't
/// in the signal.
#[allow(clippy::too_many_arguments)]
fn update(
    sim: Option<Res<Sim>>,
    mode: Res<State<CamMode>>,
    menu: Res<State<MenuState>>,
    mut input: ResMut<VideoInput>,
    effect: Res<VideoEffect>,
    time: Res<Time<Real>>,
    mut source: Local<ChipSource>,
    mut osd_source: Local<OsdImageSource>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    window: Single<&Window, With<PrimaryWindow>>,
    layer: Single<(&mut DrawLayer, &mut Visibility), With<OsdLayer>>,
) {
    let (mut layer, mut visibility) = layer.into_inner();
    let frame = sim
        .as_deref()
        .filter(|_| *mode.get() == CamMode::Drone)
        .and_then(Sim::view);
    let (Some(frame), Some(api)) = (frame, fpv::api()) else {
        input.frame = None;
        visibility.set_if_neq(Visibility::Hidden);
        return;
    };
    let mut feed = frame.video_feed;
    if *effect != VideoEffect::Libfpv {
        feed.flags = 0;
    }

    let chip = if osd_in_signal(&feed) {
        let rows = osd_rows(&feed);
        if let Some((width, _, revision, font)) = fpv::texture(api, TEXTURE_OSD_FONT) {
            if source.chip.is_none()
                || source.rows != rows
                || source.font != revision
                || source.grid[..] != frame.osd[..]
            {
                source.chip = Some(Arc::new(build_chip(&frame.osd, rows, width, font)));
                source.grid = frame.osd.to_vec();
                source.rows = rows;
                source.font = revision;
            }
        }
        source.chip.clone()
    } else {
        None
    };

    let style = match *effect {
        VideoEffect::Libfpv if feed.flags == 0 => 0,
        _ => feed.osd_style,
    };
    let tryp = (*effect == VideoEffect::Tryp).then(|| {
        let size = (window.physical_size() / 2).max(UVec2::ONE);
        let font = fpv::texture(api, TEXTURE_OSD_FONT).map_or(0, |t| t.2);
        let key = (frame.osd.to_vec(), size, style, feed.osd_rows, font);
        if osd_source.image.is_none() || osd_source.key != key {
            let mut pixels = vec![0; (size.x * size.y * 4) as usize];
            // SAFETY: the buffer holds size.y rows of size.x * 4 bytes
            let result = unsafe {
                (api.osd_render_rgba)(
                    frame,
                    pixels.as_mut_ptr(),
                    size.x,
                    size.y,
                    size.x * 4,
                    style as i32,
                )
            };
            fpv::check("osd_render_rgba", result);
            osd_source.image = Some(Arc::new(OsdImage { size, pixels }));
            osd_source.key = key;
        }
        (
            osd_source.image.clone().expect("osd image"),
            time.elapsed_secs_wrapped(),
        )
    });

    input.frame = Some(VideoFrame {
        feed,
        k: Vec2::new(frame.camera.distortion_k1, frame.camera.distortion_k2),
        zoom: frame.camera.distortion_zoom,
        chip: chip.clone(),
        tryp: tryp.clone(),
    });

    // the OSD over the picture: digital (the goggles draw it) or effects off; not over the menu
    let data = if chip.is_none() && tryp.is_none() && *menu.get() == MenuState::Closed {
        let size = window.size();
        // SAFETY: the draw data stays valid until the next call
        unsafe { (api.osd_draw_data)(frame, size.x, size.y, style as i32).as_ref() }
    } else {
        None
    };
    fpv::draw_layer(
        api,
        data,
        window.size(),
        &mut layer,
        &mut visibility,
        &mut meshes,
        &mut images,
        &mut materials,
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

    /// Keeps `slot` at `size`, recreating it otherwise; returns whether it was recreated.
    fn ensure(
        slot: &mut Option<Self>,
        device: &RenderDevice,
        label: &'static str,
        size: UVec2,
        usage: TextureUsages,
    ) -> bool {
        if slot.as_ref().is_some_and(|t| t.size == size) {
            return false;
        }
        *slot = Some(Self::new(device, label, size, usage));
        true
    }

    fn upload(&self, queue: &RenderQueue, pixels: &[u8]) {
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            pixels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.size.x * 4),
                rows_per_image: None,
            },
            Extent3d {
                width: self.size.x,
                height: self.size.y,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// Signal pipelines, by mode: lens only, analog, digital, the camera's sensor, the link's noise.
const LENS: usize = 0;
const SENSOR: usize = 3;
const NOISE: usize = 4;
const ENTRY_POINTS: [&str; 5] = [
    "fs_lens",
    "fs_analog",
    "fs_digital",
    "fs_sensor",
    "fs_noise",
];

#[derive(Resource)]
struct Video {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    shader: Handle<Shader>,
    fullscreen: FullscreenShader,
    signal_pipelines: [CachedRenderPipelineId; 5],
    present_pipelines: HashMap<TextureFormat, CachedRenderPipelineId>,
    tryp_pipelines: HashMap<TextureFormat, CachedRenderPipelineId>,
    /// Uniforms per pass: noise, sensor, signal, present, TRYP Digital.
    buffers: [Buffer; 5],
    dummy: Target,
    /// The signal, ping-pong: `signal[cur]` is the latest.
    signal: [Option<Target>; 2],
    cur: usize,
    have: bool,
    field: u32,
    flags: u32,
    sensor: Option<Target>,
    noise: Option<Target>,
    lines: Option<Target>,
    osd: Option<Target>,
    chip: Option<Arc<OsdChip>>,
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
    let shader: Handle<Shader> = asset_server.load(SHADER);
    let signal_pipelines = ENTRY_POINTS.map(|entry| {
        pipeline_cache.queue_render_pipeline(pipeline_descriptor(
            &layout,
            &shader,
            &fullscreen,
            entry,
            TextureFormat::Rgba8Unorm,
        ))
    });
    let buffers = std::array::from_fn(|_| {
        device.create_buffer(&BufferDescriptor {
            label: Some("video_params"),
            size: Params::min_size().get(),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    });
    commands.insert_resource(Video {
        layout,
        sampler,
        shader,
        fullscreen: fullscreen.clone(),
        signal_pipelines,
        present_pipelines: HashMap::default(),
        tryp_pipelines: HashMap::default(),
        buffers,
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

/// One fullscreen pass: writes `params` to `buffer`, binds `textures` (scene, osd, lines,
/// history, noise) and draws into `target`.
#[allow(clippy::too_many_arguments)]
fn pass(
    ctx: &mut RenderContext,
    device: &RenderDevice,
    queue: &RenderQueue,
    video: &Video,
    layout: &bevy::render::render_resource::BindGroupLayout,
    pipeline: &RenderPipeline,
    buffer: &Buffer,
    params: &Params,
    textures: [&TextureView; 5],
    target: &TextureView,
) {
    let mut bytes = UniformBuffer::new(Vec::<u8>::new());
    bytes.write(params).expect("video params");
    queue.write_buffer(buffer, 0, bytes.as_ref());
    let bind_group = device.create_bind_group(
        "video_bind_group",
        layout,
        &BindGroupEntries::sequential((
            textures[0],
            textures[1],
            textures[2],
            textures[3],
            textures[4],
            &video.sampler,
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
    let queue_pipeline = |entry| {
        pipeline_cache.queue_render_pipeline(pipeline_descriptor(
            &video.layout,
            &video.shader,
            &video.fullscreen,
            entry,
            format,
        ))
    };
    let present_id = *video
        .present_pipelines
        .entry(format)
        .or_insert_with(|| queue_pipeline("fs_present"));
    let tryp_id = *video
        .tryp_pipelines
        .entry(format)
        .or_insert_with(|| queue_pipeline("fs_tryp"));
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

    let vf = &frame.feed;
    let flags = vf.flags;
    let noise = flags & VIDEO_FEED_NOISE != 0;
    let res = flags & VIDEO_FEED_RESOLUTION != 0;
    let mode = match (flags, vf.system == VIDEO_DIGITAL) {
        (0, _) => LENS,
        (_, false) => 1,
        (_, true) => 2,
    };
    let osd_in = mode == 1 && frame.chip.is_some();
    let active = active_lines(vf);
    let total = if vf.system == VIDEO_PAL { 313 } else { 263 };
    let samples = if (1..=4096).contains(&vf.raster_width) {
        vf.raster_width
    } else {
        720
    };

    // the picture on the screen: the camera's aspect with black bars, or all of it
    let size = view_target.main_texture().size();
    let fb = Vec2::new(size.width as f32, size.height as f32);
    let mut rect = Vec4::new(0.0, 0.0, fb.x, fb.y);
    let mut pic_aspect = fb.x / fb.y;
    let shown = if vf.display_aspect > 0.1 {
        vf.display_aspect
    } else if vf.picture_aspect > 0.1 {
        vf.picture_aspect
    } else {
        4.0 / 3.0
    };
    if res && vf.picture_aspect > 0.1 {
        pic_aspect = vf.picture_aspect;
        if fb.x / fb.y > shown {
            rect.z = fb.y * shown;
            rect.x = (fb.x - rect.z) * 0.5;
        } else {
            rect.w = fb.x / shown;
            rect.y = (fb.y - rect.w) * 0.5;
        }
    }
    // the signal's raster: an analog field, a digital frame, or the screen's pixels
    let raster = match (res, mode) {
        (true, 1) => UVec2::new(vf.raster_width * UP, active * UP),
        (true, 2) => UVec2::new(vf.raster_width, vf.raster_height),
        _ => UVec2::new(rect.z as u32, rect.w as u32),
    }
    .max(UVec2::ONE);

    let usage = TextureUsages::RENDER_ATTACHMENT;
    let mut resized = false;
    for slot in &mut video.signal {
        resized |= Target::ensure(slot, &device, "video_signal", raster, usage);
    }
    if resized {
        video.have = false;
    }

    let post_process = view_target.post_process_write();
    let fresh = !video.have || flags == 0 || vf.field != video.field || flags != video.flags;
    let hold = mode == 2 && noise && vf.frozen != 0 && video.have;
    let lens = Vec2::new(frame.k.x, frame.k.y);
    let zoom = if frame.zoom > 0.0 { frame.zoom } else { 1.0 };
    let scene_aspect = fb.x / fb.y;
    let luma_cycles = if vf.luma_cycles > 1.0 {
        vf.luma_cycles
    } else {
        250.0
    };

    if fresh && !hold {
        if osd_in {
            let chip = frame.chip.clone().expect("osd_in");
            if !video.chip.as_ref().is_some_and(|c| Arc::ptr_eq(c, &chip)) {
                let size = UVec2::new(360, chip.lines);
                Target::ensure(
                    &mut video.osd,
                    &device,
                    "video_osd",
                    size,
                    TextureUsages::COPY_DST,
                );
                video.osd.as_ref().unwrap().upload(&queue, &chip.pixels);
                video.chip = Some(chip);
            }
        }
        if noise && mode == 1 {
            let count = vf.line_count.clamp(1, 320);
            let size = UVec2::new(2, count);
            Target::ensure(
                &mut video.lines,
                &device,
                "video_lines",
                size,
                TextureUsages::COPY_DST,
            );
            video
                .lines
                .as_ref()
                .unwrap()
                .upload(&queue, &vf.lines[..count as usize * 8]);
            // the link's noise at the signal's own samples and lines, once a field
            let size = UVec2::new(2 * samples, total);
            Target::ensure(&mut video.noise, &device, "video_noise", size, usage);
            let params = Params {
                raster: size.as_vec2(),
                samples: samples as f32,
                seed: vf.seed,
                luma_cycles,
                ..default()
            };
            let d = &video.dummy.view;
            pass(
                &mut ctx,
                &device,
                &queue,
                video,
                &layout,
                signal_pipelines[NOISE],
                &video.buffers[0],
                &params,
                [d, d, &video.lines.as_ref().unwrap().view, d, d],
                &video.noise.as_ref().unwrap().view,
            );
        }
        // the camera's sensor: the scene through the lens at the camera's own pixels
        let sensor = res && mode == 1;
        if sensor {
            let size = UVec2::new(raster.x * 4 / 3, 2 * active * UP);
            Target::ensure(&mut video.sensor, &device, "video_sensor", size, usage);
            let params = Params {
                raster: size.as_vec2(),
                pic_aspect,
                scene_aspect,
                k: lens,
                zoom,
                ..default()
            };
            let d = &video.dummy.view;
            pass(
                &mut ctx,
                &device,
                &queue,
                video,
                &layout,
                signal_pipelines[SENSOR],
                &video.buffers[1],
                &params,
                [post_process.source, d, d, d, d],
                &video.sensor.as_ref().unwrap().view,
            );
        }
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
            k: lens,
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
            chroma_cycles: if vf.chroma_cycles > 1.0 {
                vf.chroma_cycles
            } else {
                53.0
            },
            subcarrier: if vf.subcarrier_cycles > 1.0 {
                vf.subcarrier_cycles
            } else {
                188.5
            },
            sharpen: vf.sharpening,
            parity: (vf.field_parity & 1) as f32,
            roll: vf.roll,
            seed: vf.seed,
            active_lines: active as f32,
            total_lines: total as f32,
            blocks: vf.block_errors,
            softness: if noise { vf.softness } else { 0.0 },
            osd_lines: (18 * osd_rows(vf)) as f32,
            osd_aspect: shown,
            samples: samples as f32,
            ..default()
        };
        let d = &video.dummy.view;
        let scene = if sensor {
            &video.sensor.as_ref().unwrap().view
        } else {
            post_process.source
        };
        let osd = match (osd_in, &video.osd) {
            (true, Some(t)) => &t.view,
            _ => d,
        };
        let (lines, noise_view) = match (noise && mode == 1, &video.lines, &video.noise) {
            (true, Some(l), Some(n)) => (&l.view, &n.view),
            _ => (d, d),
        };
        let [a, b] = &video.signal;
        let (target, history) = if next == 0 { (a, b) } else { (b, a) };
        pass(
            &mut ctx,
            &device,
            &queue,
            video,
            &layout,
            signal_pipelines[mode],
            &video.buffers[2],
            &params,
            [
                scene,
                osd,
                lines,
                &history.as_ref().unwrap().view,
                noise_view,
            ],
            &target.as_ref().unwrap().view,
        );
        video.cur = next;
        video.have = true;
        video.field = vf.field;
        video.flags = flags;
    }

    // the goggles
    let params = Params {
        rect,
        rows: Vec2::new(
            if res && mode == 1 { active as f32 } else { 0.0 },
            (vf.field_parity & 1) as f32,
        ),
        tex_size: raster.as_vec2(),
        target_size: fb,
        ..default()
    };
    let d = &video.dummy.view;
    pass(
        &mut ctx,
        &device,
        &queue,
        video,
        &layout,
        present,
        &video.buffers[3],
        &params,
        [&video.signal[video.cur].as_ref().unwrap().view, d, d, d, d],
        post_process.destination,
    );

    // TRYP Digital's goggles over the lens' picture, the OSD inside it
    let Some((image, time)) = &frame.tryp else {
        return;
    };
    if !video
        .tryp_image
        .as_ref()
        .is_some_and(|i| Arc::ptr_eq(i, image))
    {
        Target::ensure(
            &mut video.tryp_osd,
            &device,
            "video_tryp_osd",
            image.size,
            TextureUsages::COPY_DST,
        );
        video
            .tryp_osd
            .as_ref()
            .unwrap()
            .upload(&queue, &image.pixels);
        video.tryp_image = Some(image.clone());
    }
    let post_process = view_target.post_process_write();
    let params = Params {
        seed: *time,
        ..default()
    };
    pass(
        &mut ctx,
        &device,
        &queue,
        video,
        &layout,
        tryp,
        &video.buffers[4],
        &params,
        [
            post_process.source,
            &video.tryp_osd.as_ref().unwrap().view,
            d,
            d,
            d,
        ],
        post_process.destination,
    );
}
