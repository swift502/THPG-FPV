//! Free-fly camera with auto exposure and tonemapping, and the display
//! settings (window mode, VSync, frame cap, anti-aliasing, DLSS sharpness, motion blur; shadow cascades are applied by
//! `sky.rs`). The cursor is hidden and locked while the window is focused and nothing needs it (see
//! [`cursor_free`]); the free camera then looks around with the mouse. Exclusive fullscreen is always on top only
//! while the game has focus, so another app's focused window draws over it.

use bevy::{
    anti_alias::{
        contrast_adaptive_sharpening::ContrastAdaptiveSharpening,
        dlss::{Dlss, DlssPerfQualityMode},
        fxaa::{Fxaa, Sensitivity},
        smaa::{Smaa, SmaaPreset},
    },
    camera::MainPassResolutionOverride,
    camera_controller::free_camera::{
        FreeCamera, FreeCameraPlugin, FreeCameraState, run_freecamera_controller,
    },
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
    render::{
        Render, RenderApp, RenderSystems,
        camera::{MipBias, TemporalJitter},
        view::{ColorGrading, ExtractedView, prepare_view_uniforms},
    },
    window::{
        CursorGrabMode, CursorOptions, MonitorSelection, PresentMode, PrimaryWindow,
        RawHandleWrapper, VideoModeSelection, WindowMode,
    },
};

use crate::{
    env,
    fpv::{OverlayInput, drone::CamMode},
    screenshot::ScreenshotRequest,
    ui::menu::{MenuState, Typing},
};

pub fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin)
        .init_resource::<ExposureCompensation>()
        .init_resource::<DisplaySettings>()
        .add_systems(Startup, setup)
        .add_systems(PostUpdate, reset_dlss_on_cut)
        .add_systems(
            RunFixedMainLoop,
            pause_camera.before(run_freecamera_controller),
        )
        .add_systems(
            Update,
            (
                apply_exposure.run_if(resource_changed::<ExposureCompensation>),
                apply_display.run_if(resource_changed::<DisplaySettings>),
                grab_cursor.run_if(not(resource_exists::<ScreenshotRequest>)),
                free_look,
                on_top_while_focused,
            ),
        );
    app.sub_app_mut(RenderApp).add_systems(
        Render,
        dlss_mip_bias
            .in_set(RenderSystems::PrepareResources)
            .before(prepare_view_uniforms),
    );
}

// Bevy 0.20 sets the SDK bias only on context creation. Camera extraction overwrites it
// on subsequent frames. Keep the same bias for the lifetime of the resolution override.
fn dlss_mip_bias(
    mut views: Query<(
        &Dlss,
        &ExtractedView,
        Ref<MainPassResolutionOverride>,
        &mut MipBias,
    )>,
) {
    for (dlss, view, size, mut bias) in &mut views {
        bias.0 = (size.0.x as f32 / view.viewport.z as f32).log2() - 1.0;
        if size.is_changed() {
            info!(
                "DLSS {:?}: {}x{} -> {}x{}",
                dlss.perf_quality_mode, size.0.x, size.0.y, view.viewport.z, view.viewport.w
            );
        }
    }
}

/// Discard the previous view after a respawn, portal jump or camera switch.
fn reset_dlss_on_cut(
    camera: Single<(&Transform, &mut Dlss), With<Camera3d>>,
    mode: Res<State<CamMode>>,
    mut last: Local<Option<Vec3>>,
) {
    let (pose, mut dlss) = camera.into_inner();
    let previous = last.replace(pose.translation);
    if mode.is_changed() || previous.is_none_or(|p| p.distance_squared(pose.translation) > 25.0) {
        dlss.reset = true;
    }
}

/// Absolute compensation in EV for rendering, reports and `THPG_EV`. The menu edits an offset.
#[derive(Resource)]
pub struct ExposureCompensation(pub f32);

impl Default for ExposureCompensation {
    fn default() -> Self {
        Self(env::parse("THPG_EV").unwrap_or(DEFAULT_EV))
    }
}

/// Camera compensation at zero on the exposure slider.
pub const DEFAULT_EV: f32 = -1.8;
pub const DEFAULT_MIN_EXPOSURE: f32 = -3.5;

/// Applied as the camera's colour grading exposure, which the tonemapper adds
/// to the auto exposure result.
fn apply_exposure(compensation: Res<ExposureCompensation>, mut grading: Single<&mut ColorGrading>) {
    grading.global.exposure = compensation.0;
}

/// FXAA and SMAA use High. DLSS has a separate resolution preset.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AntiAliasing {
    Off,
    Fxaa,
    Smaa,
    Dlss,
}

/// Window mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowChoice {
    Windowed,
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
    pub dlss_mode: DlssPerfQualityMode,
    /// Contrast adaptive sharpening after DLSS, 0 to 1. Zero skips the pass.
    pub dlss_sharpness: f32,
    /// Sun shadow cascades, 1 to 4, 0 for no shadows. Each draws the scene once more, the main CPU cost.
    pub shadow_cascades: u32,
    /// Motion blur strength 0 to 1: the shutter angle, 0 off.
    pub motion_blur: f32,
    /// Auto exposure's metering floor in log2 luminance: how far dark scenes are brightened (lower: more).
    pub min_exposure: f32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        // `THPG_FPS_CAP` (0 for none) and `THPG_CASCADES` override, for benchmarking.
        Self {
            window_mode: WindowChoice::Fullscreen,
            vsync: false,
            fps_cap: env::parse("THPG_FPS_CAP").unwrap_or(120),
            anti_aliasing: AntiAliasing::Dlss,
            dlss_mode: DlssPerfQualityMode::Balanced,
            dlss_sharpness: 0.8,
            shadow_cascades: env::parse("THPG_CASCADES").unwrap_or(4),
            motion_blur: 0.0,
            min_exposure: DEFAULT_MIN_EXPOSURE,
        }
    }
}

fn apply_display(
    settings: Res<DisplaySettings>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
    camera: Single<(Entity, Option<&Dlss>), With<Camera3d>>,
    mut exposures: Query<&mut AutoExposure>,
    mut commands: Commands,
) {
    let mode = match settings.window_mode {
        WindowChoice::Windowed => WindowMode::Windowed,
        WindowChoice::Fullscreen => {
            WindowMode::Fullscreen(MonitorSelection::Current, VideoModeSelection::Current)
        }
    };
    if window.mode != mode {
        window.mode = mode;
    }
    let present_mode = if settings.vsync {
        PresentMode::Fifo
    } else {
        PresentMode::Immediate
    };
    if window.present_mode != present_mode {
        window.present_mode = present_mode;
    }
    for mut exposure in &mut exposures {
        if *exposure.range.start() != settings.min_exposure {
            exposure.range = settings.min_exposure..=*exposure.range.end();
        }
    }
    let (entity, dlss) = camera.into_inner();
    let mut camera = commands.entity(entity);
    if settings.anti_aliasing != AntiAliasing::Dlss {
        camera.remove::<(Dlss, TemporalJitter, MipBias)>();
    }
    if settings.anti_aliasing == AntiAliasing::Dlss && settings.dlss_sharpness > 0.0 {
        camera.insert(ContrastAdaptiveSharpening {
            sharpening_strength: settings.dlss_sharpness,
            ..default()
        });
    } else {
        camera.remove::<ContrastAdaptiveSharpening>();
    }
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
        AntiAliasing::Dlss => {
            if dlss.is_none_or(|d| d.perf_quality_mode != settings.dlss_mode) {
                let effect: Dlss = Dlss {
                    perf_quality_mode: settings.dlss_mode,
                    reset: true,
                    ..default()
                };
                camera.remove::<(Fxaa, Smaa)>().insert(effect);
            }
        }
    }
    if settings.motion_blur > 0.0 {
        camera.insert(MotionBlur {
            shutter_angle: settings.motion_blur,
            samples: 4,
        });
    } else {
        camera.remove::<MotionBlur>();
        if settings.anti_aliasing != AntiAliasing::Dlss {
            camera.remove::<MotionVectorPrepass>();
        }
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

fn setup(mut commands: Commands, mut lighting: ResMut<GlobalClusterSettings>) {
    // The only dynamic light is the directional sun.
    // One CPU cluster avoids rebuilding GPU light lists for thousands of tiles.
    lighting.gpu_clustering = None;
    // spawn selection moves it from the origin
    let transform = start_view().unwrap_or_default();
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
        // Metering range in log2 luminance of the (pre-exposed) HDR image. Its start (DisplaySettings::min_exposure,
        // set by apply_display) caps how far dark scenes are brightened: lower lifts interiors and shadows more, but
        // also turns twilight into day. The filter ignores the darkest 5% and brightest 25% of pixels, so bright
        // windows, sky and sun patches don't hold dark scenes down.
        // Adaptation speed in stops per second; Bevy's defaults (3 up, 1 down) lag badly when flying in and out of
        // shade.
        AutoExposure {
            range: DEFAULT_MIN_EXPOSURE..=18.0,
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

/// Whether something needs the cursor: the pause menu, libfpv's overlay or a report note (and spawn selection).
fn cursor_free(menu: &State<MenuState>, overlay: &OverlayInput, typing: &Typing) -> bool {
    *menu.get() != MenuState::Closed || overlay.open || overlay.wants_input || typing.active()
}

/// The free camera moves only in free camera mode, and while nothing else has the input.
fn pause_camera(
    inspect: Res<crate::inspect::Inspect>,
    cam_mode: Res<State<CamMode>>,
    menu: Res<State<MenuState>>,
    overlay: Res<OverlayInput>,
    typing: Typing,
    mut cameras: Query<&mut FreeCameraState>,
) {
    let enabled = !typing.active()
        && *menu.get() == MenuState::Closed
        && !overlay.wants_input
        && *cam_mode.get() == CamMode::Free
        && !inspect.moving_something();
    for mut camera in &mut cameras {
        if camera.enabled != enabled {
            camera.enabled = enabled;
            if !enabled {
                camera.velocity = Vec3::ZERO;
            }
        }
    }
}

/// Hides and locks the cursor while the window is focused and nothing needs it.
fn grab_cursor(
    window: Single<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
    menu: Res<State<MenuState>>,
    mode: Res<State<CamMode>>,
    overlay: Res<OverlayInput>,
    typing: Typing,
    debug_menu: Res<crate::inspect::DebugMenu>,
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
    let hide = focused
        && *mode.get() != CamMode::Spawn
        && !cursor_free(&menu, &overlay, &typing)
        && !debug_menu.0;
    // Confined, not Locked: on Windows a hidden confined cursor is held at the window's centre, while winit's lock
    // holds it wherever it is, even on another screen, where a click would take the focus away.
    let grab = if hide {
        CursorGrabMode::Confined
    } else {
        CursorGrabMode::None
    };
    if cursor.visible == hide || cursor.grab_mode != grab {
        cursor.visible = !hide;
        cursor.grab_mode = grab;
    }
}

/// Exclusive fullscreen is "always on top" (winit sets it) only while the game has focus, so whatever app is focused
/// instead draws over it.
fn on_top_while_focused(window: Single<(&Window, &RawHandleWrapper), With<PrimaryWindow>>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, HWND_NOTOPMOST, HWND_TOPMOST,
            SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
            WS_EX_TOPMOST,
        };
        let (window, handle) = *window;
        if !matches!(window.mode, WindowMode::Fullscreen(..)) {
            return;
        }
        let raw_window_handle::RawWindowHandle::Win32(handle) = handle.get_window_handle() else {
            return;
        };
        let hwnd = handle.hwnd.get();
        // async: the window belongs to the main thread
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        let focused = foreground();
        unsafe {
            let on_top = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            if focused && !on_top {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
            } else if !focused && on_top {
                // none while focus is changing hands: try again next frame
                let other = GetForegroundWindow();
                if other == 0 {
                    return;
                }
                // this alone would put us above the focused app, so then go behind it, unless it is always on top
                // itself (and so above us already)
                SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
                if GetWindowLongW(other, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 {
                    SetWindowPos(hwnd, other, 0, 0, 0, 0, flags);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Whether the OS foreground window is ours. `Window::focused` starts true and changes only on a focus event, so a
/// window Windows didn't bring forward at start (the user clicked elsewhere meanwhile) counts as focused there.
fn foreground() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        let mut pid = 0;
        unsafe {
            let hwnd = GetForegroundWindow();
            hwnd != 0 && GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid == std::process::id()
        }
    }
    #[cfg(not(windows))]
    true
}

/// Frees the cursor from the window's clip rectangle. Windows keeps a clip after its process exits, so this also
/// runs on every exit; otherwise the cursor stays trapped until another window takes it.
pub fn release_cursor() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(std::ptr::null());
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
    let [x, y, z, tx, ty, tz] = env::numbers("THPG_CAM")?;
    Some(Transform::from_xyz(x, y, z).looking_at(Vec3::new(tx, ty, tz), Vec3::Y))
}
