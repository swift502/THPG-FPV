//! Free-fly camera with auto exposure and tonemapping. It looks around with the mouse while the cursor is grabbed (see
//! `display.rs`).

use bevy::{
    camera_controller::free_camera::{
        FreeCamera, FreeCameraPlugin, FreeCameraState, run_freecamera_controller,
    },
    core_pipeline::{prepass::DepthPrepass, tonemapping::Tonemapping},
    input::{keyboard::NativeKeyCode, mouse::AccumulatedMouseMotion},
    light::{
        AtmosphereEnvironmentMapLight,
        cluster::{ClusterConfig, GlobalClusterSettings},
    },
    pbr::{AtmosphereSettings, ScreenSpaceTransmission, ScreenSpaceTransmissionQuality},
    post_process::{
        auto_exposure::AutoExposure,
        bloom::{Bloom, BloomCompositeMode, BloomPrefilter},
    },
    prelude::*,
    render::view::ColorGrading,
    window::{CursorOptions, PrimaryWindow},
};

use crate::{
    env,
    fpv::{OverlayInput, drone::CamMode},
    ui::menu::{MenuState, Typing},
};

pub fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin)
        .init_resource::<ExposureCompensation>()
        .add_systems(Startup, setup)
        .add_systems(
            RunFixedMainLoop,
            pause_camera.before(run_freecamera_controller),
        )
        .add_systems(
            Update,
            (
                apply_exposure.run_if(resource_changed::<ExposureCompensation>),
                free_look,
            ),
        );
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
/// The metering floor at zero on the darkness exposure slider.
pub const DEFAULT_MIN_EXPOSURE: f32 = -3.5;

/// Applied as the camera's colour grading exposure, which the tonemapper adds
/// to the auto exposure result.
fn apply_exposure(compensation: Res<ExposureCompensation>, mut grading: Single<&mut ColorGrading>) {
    grading.global.exposure = compensation.0;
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

/// The free camera's lens, after the drone's.
pub fn reset_lens(projection: &mut Projection) {
    if let Projection::Perspective(p) = projection {
        let default = PerspectiveProjection::default();
        p.fov = default.fov;
        p.near = default.near;
    }
}

/// Unbinds a free camera key.
const NO_KEY: KeyCode = KeyCode::Unidentified(NativeKeyCode::Unidentified);
/// Unbinds a free camera mouse button.
const NO_BUTTON: MouseButton = MouseButton::Other(u16::MAX);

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
