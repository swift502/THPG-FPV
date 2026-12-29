//! The display settings ([`DisplaySettings`]: window mode, VSync, frame cap, anti-aliasing, DLSS sharpness, motion
//! blur; shadow cascades are applied by `sky.rs`, the frame cap by `latency.rs`) and the window. The cursor is hidden
//! and locked while the window is focused and nothing needs it. Exclusive fullscreen is always on top only while the
//! game has focus, so another app's focused window draws over it.

use bevy::{
    anti_alias::{
        contrast_adaptive_sharpening::ContrastAdaptiveSharpening,
        dlss::{Dlss, DlssPerfQualityMode},
        fxaa::{Fxaa, Sensitivity},
        smaa::{Smaa, SmaaPreset},
    },
    camera::MainPassResolutionOverride,
    core_pipeline::prepass::MotionVectorPrepass,
    post_process::{auto_exposure::AutoExposure, motion_blur::MotionBlur},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        camera::{MipBias, TemporalJitter},
        view::{ExtractedView, prepare_view_uniforms},
    },
    window::{
        CursorGrabMode, CursorOptions, MonitorSelection, PresentMode, PrimaryWindow,
        RawHandleWrapper, VideoModeSelection, WindowMode,
    },
};

use super::camera::DEFAULT_MIN_EXPOSURE;
use crate::{
    env,
    fpv::{OverlayInput, drone::CamMode},
    inspect::DebugMenu,
    screenshot::ScreenshotRequest,
    ui::menu::{MenuState, Typing},
};

pub fn plugin(app: &mut App) {
    app.init_resource::<DisplaySettings>()
        .add_systems(PostUpdate, reset_dlss_on_cut)
        .add_systems(
            Update,
            (
                apply_display.run_if(resource_changed::<DisplaySettings>),
                grab_cursor.run_if(not(resource_exists::<ScreenshotRequest>)),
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

/// Hides and locks the cursor while the window is focused and nothing needs it: spawn selection, the pause menu,
/// libfpv's overlay, a report note or the debug menu.
fn grab_cursor(
    window: Single<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
    menu: Res<State<MenuState>>,
    mode: Res<State<CamMode>>,
    overlay: Res<OverlayInput>,
    typing: Typing,
    debug_menu: Res<DebugMenu>,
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
    let needed = *mode.get() == CamMode::Spawn
        || *menu.get() != MenuState::Closed
        || overlay.open
        || overlay.wants_input
        || typing.active()
        || debug_menu.0;
    let hide = focused && !needed;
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
