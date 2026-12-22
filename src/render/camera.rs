//! Free-fly camera with auto exposure and tonemapping, and the display
//! settings (window mode, vsync, frame cap, anti-aliasing, motion blur; shadow cascades are applied by
//! `sky.rs`). The cursor is hidden and locked while the window is focused and nothing needs it (see
//! [`cursor_free`]); the free camera then looks around with the mouse.

use bevy::{
    anti_alias::{
        fxaa::{Fxaa, Sensitivity},
        smaa::{Smaa, SmaaPreset},
    },
    camera_controller::free_camera::{FreeCamera, FreeCameraPlugin, FreeCameraState},
    core_pipeline::{
        prepass::{DepthPrepass, MotionVectorPrepass},
        tonemapping::Tonemapping,
    },
    input::{keyboard::NativeKeyCode, mouse::AccumulatedMouseMotion},
    light::{
        AtmosphereEnvironmentMapLight,
        cluster::{ClusterConfig, GlobalClusterSettings},
    },
    pbr::{AtmosphereSettings, ScreenSpaceTransmission, ScreenSpaceTransmissionQuality},
    post_process::{
        auto_exposure::AutoExposure,
        bloom::{Bloom, BloomCompositeMode, BloomPrefilter},
        motion_blur::MotionBlur,
    },
    prelude::*,
    render::view::ColorGrading,
    window::{
        CursorGrabMode, CursorOptions, MonitorSelection, PresentMode, PrimaryWindow,
        VideoModeSelection, WindowMode,
    },
};
use bevy_framepace::{FramepaceSettings, Limiter};

use crate::world::{WorldManifest, spawn_point};

pub fn plugin(app: &mut App) {
    #[cfg(feature = "dev")]
    if std::env::var_os("THPG_BENCH_MOVE").is_some()
        && let Some(start) = start_view()
    {
        app.add_systems(
            Update,
            (move |time: Res<Time<Real>>, mut camera: Single<&mut Transform, With<Camera3d>>| {
                // THPG_FPS_LOG=24 gives 12 seconds to settle, then 12 in motion.
                let t = (time.elapsed_secs() - 12.0).clamp(0.0, 12.0);
                camera.translation = start.translation + Vec3::X * (10.0 * t);
                camera.rotation = Quat::from_rotation_y(t * 0.25) * start.rotation;
            })
            .after(free_look),
        );
    }
    app.add_plugins(FreeCameraPlugin)
        .init_resource::<ExposureCompensation>()
        .init_resource::<DisplaySettings>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                apply_exposure.run_if(resource_changed::<ExposureCompensation>),
                apply_display.run_if(resource_changed::<DisplaySettings>),
                grab_cursor.run_if(not(resource_exists::<crate::screenshot::ScreenshotRequest>)),
                pause_camera,
                free_look,
            ),
        );
}

/// Auto exposure compensation in EV; the pause menu edits it. Positive is brighter. `THPG_EV` sets the start value.
#[derive(Resource)]
pub struct ExposureCompensation(pub f32);

impl Default for ExposureCompensation {
    fn default() -> Self {
        Self(
            std::env::var("THPG_EV")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(DEFAULT_EV),
        )
    }
}

/// Start exposure compensation; the PBR lighting runs a little bright without GI.
const DEFAULT_EV: f32 = -1.5;

/// Applied as the camera's colour grading exposure, which the tonemapper adds
/// to the auto exposure result.
fn apply_exposure(compensation: Res<ExposureCompensation>, mut grading: Single<&mut ColorGrading>) {
    grading.global.exposure = compensation.0;
}

/// Post-process anti-aliasing, at fixed quality: FXAA High, SMAA High (Bevy's defaults).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AntiAliasing {
    Off,
    Fxaa,
    Smaa,
}

/// Window mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowChoice {
    Windowed,
    /// Borderless window covering the monitor.
    Borderless,
    /// Exclusive fullscreen at the monitor's current video mode.
    Fullscreen,
}

/// Presentation and image quality; the pause menu edits them.
#[derive(Resource, Clone, Copy)]
pub struct DisplaySettings {
    pub window_mode: WindowChoice,
    pub vsync: bool,
    /// Frame rate limit, 0 for none.
    pub fps_cap: u32,
    pub anti_aliasing: AntiAliasing,
    /// Sun shadow cascades, 1 to 4, 0 for no shadows. Each draws the scene once more, the main CPU cost.
    pub shadow_cascades: u32,
    /// Motion blur strength 0 to 1: the shutter angle, 0 off.
    pub motion_blur: f32,
    /// Auto exposure's metering floor in log2 luminance: how far dark scenes are brightened (lower: more).
    pub min_exposure: f32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        // FPV wants low input lag: no vsync, and a frame cap that sleeps before input is read.
        // `THPG_FPS_CAP` (0 for none) and `THPG_CASCADES` override, for benchmarking.
        let env = |name| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<u32>().ok())
        };
        Self {
            window_mode: WindowChoice::Borderless,
            vsync: false,
            fps_cap: env("THPG_FPS_CAP").unwrap_or(120),
            anti_aliasing: AntiAliasing::Smaa,
            shadow_cascades: env("THPG_CASCADES").unwrap_or(3),
            motion_blur: 0.0,
            min_exposure: -3.5,
        }
    }
}

fn apply_display(
    settings: Res<DisplaySettings>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
    mut framepace: ResMut<FramepaceSettings>,
    camera: Single<Entity, With<Camera3d>>,
    mut exposures: Query<&mut AutoExposure>,
    mut commands: Commands,
) {
    let present_mode = if settings.vsync {
        PresentMode::AutoVsync
    } else {
        PresentMode::AutoNoVsync
    };
    if window.present_mode != present_mode {
        window.present_mode = present_mode;
    }
    let mode = match settings.window_mode {
        WindowChoice::Windowed => WindowMode::Windowed,
        WindowChoice::Borderless => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
        WindowChoice::Fullscreen => {
            WindowMode::Fullscreen(MonitorSelection::Current, VideoModeSelection::Current)
        }
    };
    if window.mode != mode {
        window.mode = mode;
    }
    for mut exposure in &mut exposures {
        if *exposure.range.start() != settings.min_exposure {
            exposure.range = settings.min_exposure..=*exposure.range.end();
        }
    }
    framepace.limiter = match settings.fps_cap {
        0 => Limiter::Off,
        fps => Limiter::from_framerate(fps as f64),
    };
    let mut camera = commands.entity(*camera);
    match settings.anti_aliasing {
        AntiAliasing::Off => {
            camera.remove::<(Fxaa, Smaa)>();
        }
        AntiAliasing::Fxaa => {
            camera.remove::<Smaa>().insert(Fxaa {
                enabled: true,
                edge_threshold: Sensitivity::High,
                edge_threshold_min: Sensitivity::High,
            });
        }
        AntiAliasing::Smaa => {
            camera.remove::<Fxaa>().insert(Smaa {
                preset: SmaaPreset::High,
            });
        }
    }
    if settings.motion_blur > 0.0 {
        camera.insert(MotionBlur {
            shutter_angle: settings.motion_blur,
            samples: 4,
        });
    } else {
        camera.remove::<(MotionBlur, MotionVectorPrepass)>();
    }
}

/// Bloom past a high threshold, added on top: only the sun and the brightest glints glow.
/// The threshold is in the HDR image's values (camera exposure, before auto exposure).
const BLOOM: Bloom = Bloom {
    intensity: 1.0,
    low_frequency_boost: 1.0,
    low_frequency_boost_curvature: 0.95,
    prefilter: BloomPrefilter {
        threshold: 60_000.0,
        threshold_softness: 0.1,
    },
    composite_mode: BloomCompositeMode::Additive,
    ..Bloom::NATURAL
};

fn setup(
    mut commands: Commands,
    manifest: Res<WorldManifest>,
    mut lighting: ResMut<GlobalClusterSettings>,
) {
    // The sun is directional and a single irradiance volume covers the map.
    // One CPU cluster avoids rebuilding GPU light lists for thousands of tiles.
    lighting.gpu_clustering = None;
    let spawn = spawn_point(&manifest);
    let transform = start_view().unwrap_or_else(|| {
        Transform::from_translation(spawn + Vec3::new(0.0, 6.0, 0.0))
            .looking_at(spawn + Vec3::new(40.0, 4.0, 40.0), Vec3::Y)
    });
    commands.spawn((
        Camera3d::default(),
        ClusterConfig::Single,
        // no MSAA (Bevy's default is 4x): anti-aliasing is post-process only
        Msaa::Off,
        // the libfpv overlay's 2D camera draws later
        IsDefaultUiCamera,
        transform,
        Projection::Perspective(PerspectiveProjection {
            far: 5000.0,
            ..default()
        }),
        // WASD, Q / E, Shift and the wheel only: no cursor grab keys (see free_look), view snaps or reverse
        FreeCamera {
            walk_speed: 12.0,
            run_speed: 45.0,
            mouse_key_cursor_grab: NO_BUTTON,
            keyboard_key_toggle_cursor_grab: NO_KEY,
            key_snap_reverse: NO_KEY,
            axis_top: NO_KEY,
            axis_right: NO_KEY,
            axis_front: NO_KEY,
            ..default()
        },
        // Metering range in log2 luminance of the (pre-exposed) HDR image. Its
        // start (DisplaySettings::min_exposure, set by apply_display) caps how far dark scenes are brightened: lower lifts interiors
        // and shadows more, but also turns twilight into day. The filter ignores
        // the darkest 5% and brightest 25% of pixels, so bright windows, sky and
        // sun patches don't hold dark scenes down.
        // Adaptation speed in stops per second; Bevy's defaults (3 up, 1 down) lag badly when flying in and out of shade.
        AutoExposure {
            range: -3.5..=18.0,
            filter: 0.05..=0.75,
            speed_brighten: 10.0,
            speed_darken: 8.0,
            ..default()
        },
        ColorGrading::default(),
        Tonemapping::AcesFitted,
        BLOOM,
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
        // the bed's depth under water, and its screen-space reflections (water.rs)
        DepthPrepass,
        // a copy of the scene before water draws: what it refracts and reflects (water.rs)
        ScreenSpaceTransmission {
            steps: 1,
            quality: ScreenSpaceTransmissionQuality::Low,
        },
    ));
}

/// Unbinds a free camera key.
const NO_KEY: KeyCode = KeyCode::Unidentified(NativeKeyCode::Unidentified);
/// Unbinds a free camera mouse button.
const NO_BUTTON: MouseButton = MouseButton::Other(u16::MAX);

/// Whether something needs the cursor: the pause menu, libfpv's overlay or a report note.
fn cursor_free(
    menu: &State<crate::ui::menu::MenuState>,
    overlay: &crate::fpv::OverlayInput,
    typing: &crate::ui::menu::Typing,
) -> bool {
    *menu.get() != crate::ui::menu::MenuState::Closed
        || overlay.open
        || overlay.wants_input
        || typing.active()
}

/// The free camera moves only in free camera mode, and while nothing else has the input.
fn pause_camera(
    cam_mode: Res<State<crate::fpv::drone::CamMode>>,
    menu: Res<State<crate::ui::menu::MenuState>>,
    overlay: Res<crate::fpv::OverlayInput>,
    typing: crate::ui::menu::Typing,
    mut cameras: Query<&mut FreeCameraState>,
) {
    let enabled = !typing.active()
        && *menu.get() == crate::ui::menu::MenuState::Closed
        && !overlay.wants_input
        && *cam_mode.get() == crate::fpv::drone::CamMode::Free;
    for mut camera in &mut cameras {
        if camera.enabled != enabled {
            camera.enabled = enabled;
        }
    }
}

/// Hides and locks the cursor while the window is focused and nothing needs it.
fn grab_cursor(
    window: Single<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
    menu: Res<State<crate::ui::menu::MenuState>>,
    overlay: Res<crate::fpv::OverlayInput>,
    typing: crate::ui::menu::Typing,
    mut was_focused: Local<bool>,
) {
    let (window, mut cursor) = window.into_inner();
    let focused = window.focused && foreground();
    // winit (Windows) only releases its cursor clip while the window is focused, so a grab dropped on focus loss
    // (Start menu, Alt+Tab) would keep the cursor trapped in the window's rectangle.
    if *was_focused && !focused {
        release_cursor();
    }
    *was_focused = focused;
    let hide = focused && !cursor_free(&menu, &overlay, &typing);
    let grab = if hide {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };
    if cursor.visible == hide || cursor.grab_mode != grab {
        cursor.visible = !hide;
        cursor.grab_mode = grab;
    }
}

/// Whether the OS foreground window is ours. `Window::focused` starts true and changes only on a focus event, so a
/// window Windows didn't bring forward at start (the user clicked elsewhere meanwhile) counts as focused there.
fn foreground() -> bool {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetForegroundWindow() -> *mut std::ffi::c_void;
            fn GetWindowThreadProcessId(hwnd: *mut std::ffi::c_void, pid: *mut u32) -> u32;
        }
        let mut pid = 0;
        unsafe {
            let hwnd = GetForegroundWindow();
            !hwnd.is_null()
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == std::process::id()
        }
    }
    #[cfg(not(windows))]
    true
}

/// Frees the cursor from the window's clip rectangle. Windows keeps a clip after its process exits, so this also
/// runs on every exit; otherwise the cursor stays trapped until another window takes it.
pub fn release_cursor() {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn ClipCursor(rect: *const std::ffi::c_void) -> i32;
        }
        unsafe { ClipCursor(std::ptr::null()) };
    }
}

/// Mouse look for the free camera, whenever it's active and the cursor is grabbed (Bevy's controller only looks
/// while a grab button is held).
fn free_look(
    motion: Res<AccumulatedMouseMotion>,
    cursor: Single<&CursorOptions, With<PrimaryWindow>>,
    camera: Single<(&mut Transform, &mut FreeCameraState, &FreeCamera)>,
) {
    let (mut transform, mut state, config) = camera.into_inner();
    if !state.enabled || cursor.visible || motion.delta == Vec2::ZERO {
        return;
    }
    // Bevy's controller: 1/180 radian per dot, times the sensitivity
    let scale = config.sensitivity / 180.0;
    state.pitch = (state.pitch - motion.delta.y * scale)
        .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
    state.yaw -= motion.delta.x * scale;
    transform.rotation = Quat::from_euler(EulerRot::ZYX, 0.0, state.yaw, state.pitch);
}

/// `THPG_CAM="x,y,z,tx,ty,tz"` overrides the start view (eye, target).
fn start_view() -> Option<Transform> {
    let v = std::env::var("THPG_CAM")
        .ok()?
        .split(',')
        .map(|v| v.trim().parse::<f32>().ok())
        .collect::<Option<Vec<_>>>()
        .filter(|v| v.len() == 6)?;
    Some(Transform::from_xyz(v[0], v[1], v[2]).looking_at(Vec3::new(v[3], v[4], v[5]), Vec3::Y))
}
