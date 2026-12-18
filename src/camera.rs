//! Free-fly camera with auto exposure, tonemapping and bloom, and the display
//! settings (vsync, frame cap, DLSS).

use bevy::{
    anti_alias::dlss::{
        Dlss, DlssPerfQualityMode, DlssSuperResolutionFeature, DlssSuperResolutionSupported,
    },
    camera_controller::free_camera::{FreeCamera, FreeCameraPlugin},
    core_pipeline::{
        prepass::{DepthPrepass, MotionVectorPrepass},
        tonemapping::Tonemapping,
    },
    input::keyboard::Key,
    light::AtmosphereEnvironmentMapLight,
    pbr::AtmosphereSettings,
    post_process::{auto_exposure::AutoExposure, bloom::Bloom},
    prelude::*,
    render::{
        camera::{MipBias, TemporalJitter},
        view::ColorGrading,
    },
    window::{MonitorSelection, PresentMode, PrimaryWindow, WindowMode},
};
use bevy_framepace::{FramepaceSettings, Limiter};

use crate::world::{WorldManifest, spawn_point};

pub fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin)
        .init_resource::<ExposureCompensation>()
        .init_resource::<DisplaySettings>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                (
                    adjust_exposure.run_if(crate::menu::controls_active),
                    apply_exposure.run_if(resource_changed::<ExposureCompensation>),
                )
                    .chain(),
                toggle_fullscreen,
                apply_display.run_if(resource_changed::<DisplaySettings>),
            ),
        );
}

/// Auto exposure compensation in EV: + / - (by character, so any keyboard
/// layout, or the numpad). Positive is brighter. `THPG_EV` sets the start value.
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

const EV_STEP: f32 = 0.5;
/// Start exposure compensation; the PBR lighting runs a little bright without GI.
const DEFAULT_EV: f32 = -1.5;

fn adjust_exposure(keys: Res<ButtonInput<Key>>, mut compensation: ResMut<ExposureCompensation>) {
    let mut delta = 0.0;
    for key in keys.get_just_pressed() {
        if let Key::Character(c) = key {
            match c.as_str() {
                "+" | "=" => delta += 1.0,
                "-" => delta -= 1.0,
                _ => {}
            }
        }
    }
    if delta != 0.0 {
        compensation.0 = (compensation.0 + delta * EV_STEP).clamp(-8.0, 8.0);
    }
}

/// Applied as the camera's colour grading exposure, which the tonemapper adds
/// to the auto exposure result.
fn apply_exposure(compensation: Res<ExposureCompensation>, mut grading: Single<&mut ColorGrading>) {
    grading.global.exposure = compensation.0;
}

/// Presentation and upscaling; the pause menu edits them.
#[derive(Resource, Clone, Copy)]
pub struct DisplaySettings {
    /// Borderless fullscreen on the window's monitor (Alt+Enter), else windowed.
    pub fullscreen: bool,
    pub vsync: bool,
    /// Frame rate limit, 0 for none.
    pub fps_cap: u32,
    /// DLSS upscaling, where supported (an NVIDIA RTX GPU).
    pub dlss: bool,
    pub dlss_mode: DlssPerfQualityMode,
    /// Sun shadow cascades, 1 to 4. Each draws the scene once more, the main CPU cost.
    pub shadow_cascades: u32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        // FPV wants low input lag: no vsync, and a frame cap that sleeps before input is read.
        // `THPG_FPS_CAP` (0 for none), `THPG_DLSS=1` and `THPG_CASCADES` override, for benchmarking.
        let env = |name| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<u32>().ok())
        };
        Self {
            fullscreen: false,
            vsync: false,
            fps_cap: env("THPG_FPS_CAP").unwrap_or(120),
            dlss: env("THPG_DLSS").is_some_and(|v| v != 0),
            dlss_mode: DlssPerfQualityMode::Performance,
            shadow_cascades: env("THPG_CASCADES").unwrap_or(3),
        }
    }
}

/// Alt+Enter, also while the menu is open.
fn toggle_fullscreen(keys: Res<ButtonInput<KeyCode>>, mut settings: ResMut<DisplaySettings>) {
    let alt = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    if alt && keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter]) {
        settings.fullscreen = !settings.fullscreen;
    }
}

fn apply_display(
    settings: Res<DisplaySettings>,
    supported: Option<Res<DlssSuperResolutionSupported>>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
    mut framepace: ResMut<FramepaceSettings>,
    camera: Single<(Entity, Option<&mut Dlss>), With<Camera3d>>,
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
    let mode = if settings.fullscreen {
        WindowMode::BorderlessFullscreen(MonitorSelection::Current)
    } else {
        WindowMode::Windowed
    };
    if window.mode != mode {
        window.mode = mode;
    }
    framepace.limiter = match settings.fps_cap {
        0 => Limiter::Off,
        fps => Limiter::from_framerate(fps as f64),
    };
    // DLSS renders fewer pixels and upscales (and anti-aliases)
    let (entity, dlss) = camera.into_inner();
    match (settings.dlss && supported.is_some(), dlss) {
        (true, Some(mut dlss)) if dlss.perf_quality_mode != settings.dlss_mode => {
            dlss.perf_quality_mode = settings.dlss_mode;
        }
        (true, None) => {
            commands.entity(entity).insert((
                Dlss::<DlssSuperResolutionFeature> {
                    perf_quality_mode: settings.dlss_mode,
                    ..default()
                },
                Msaa::Off,
            ));
        }
        // also drop what DLSS pulled in: left behind, the jitter would shake the image
        (false, Some(_)) => {
            commands
                .entity(entity)
                .remove::<(
                    Dlss,
                    TemporalJitter,
                    MipBias,
                    DepthPrepass,
                    MotionVectorPrepass,
                )>()
                .insert(Msaa::default());
        }
        _ => {}
    }
}

fn setup(mut commands: Commands, manifest: Res<WorldManifest>) {
    let spawn = spawn_point(&manifest);
    let transform = start_view().unwrap_or_else(|| {
        Transform::from_translation(spawn + Vec3::new(0.0, 6.0, 0.0))
            .looking_at(spawn + Vec3::new(40.0, 4.0, 40.0), Vec3::Y)
    });
    commands.spawn((
        Camera3d::default(),
        // the libfpv overlay's 2D camera draws later
        IsDefaultUiCamera,
        transform,
        Projection::Perspective(PerspectiveProjection {
            far: 5000.0,
            ..default()
        }),
        FreeCamera {
            walk_speed: 12.0,
            run_speed: 45.0,
            ..default()
        },
        // Metering range in log2 luminance of the (pre-exposed) HDR image. Its
        // start caps how far dark scenes are brightened: lower lifts interiors
        // and shadows more, but also turns twilight into day. The filter ignores
        // the darkest 5% and brightest 25% of pixels, so bright windows, sky and
        // sun patches don't hold dark scenes down.
        // Adaptation speed in stops per second; Bevy's defaults (3 up, 1 down) lag badly when flying in and out of shade.
        AutoExposure {
            range: -4.0..=18.0,
            filter: 0.05..=0.75,
            speed_brighten: 10.0,
            speed_darken: 8.0,
            ..default()
        },
        ColorGrading::default(),
        Tonemapping::AcesFitted,
        Bloom::NATURAL,
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
    ));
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
