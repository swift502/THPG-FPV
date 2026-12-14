//! Free-fly camera with auto exposure, tonemapping and bloom.

use bevy::{
    anti_alias::dlss::{Dlss, DlssPerfQualityMode, DlssSuperResolutionFeature, DlssSuperResolutionSupported},
    camera_controller::free_camera::{FreeCamera, FreeCameraPlugin},
    core_pipeline::tonemapping::Tonemapping,
    render::view::ColorGrading,
    light::AtmosphereEnvironmentMapLight,
    input::keyboard::Key,
    pbr::AtmosphereSettings,
    post_process::{
        auto_exposure::AutoExposure,
        bloom::Bloom,
    },
    prelude::*,
};

use crate::world::{spawn_point, WorldManifest};

pub fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin)
        .init_resource::<ExposureCompensation>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (adjust_exposure.run_if(crate::report::not_typing), apply_exposure.run_if(resource_changed::<ExposureCompensation>)).chain(),
        );
}

/// Auto exposure compensation in EV: + / - (by character, so any keyboard
/// layout, or the numpad). Positive is brighter. `THPG_EV` sets the start value.
#[derive(Resource)]
pub struct ExposureCompensation(pub f32);

impl Default for ExposureCompensation {
    fn default() -> Self {
        Self(std::env::var("THPG_EV").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_EV))
    }
}

const EV_STEP: f32 = 0.5;
/// Start exposure compensation; the PBR lighting runs a little bright without GI.
const DEFAULT_EV: f32 = -1.0;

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

/// DLSS Performance upscaling. Off for now; kept wired up for Solari.
const DLSS: bool = false;

fn setup(mut commands: Commands, manifest: Res<WorldManifest>, dlss: Option<Res<DlssSuperResolutionSupported>>) {
    let spawn = spawn_point(&manifest);
    let transform = start_view().unwrap_or_else(|| {
        Transform::from_translation(spawn + Vec3::new(0.0, 6.0, 0.0))
            .looking_at(spawn + Vec3::new(40.0, 4.0, 40.0), Vec3::Y)
    });
    let mut camera = commands.spawn((
        Camera3d::default(),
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
        AutoExposure {
            range: -4.0..=18.0,
            filter: 0.05..=0.75,
            ..default()
        },
        ColorGrading::default(),
        Tonemapping::AcesFitted,
        Bloom::NATURAL,
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
    ));
    // DLSS renders at a quarter of the pixels and upscales (and anti-aliases)
    if !DLSS {
        return;
    }
    if dlss.is_some() {
        camera.insert((
            Dlss::<DlssSuperResolutionFeature> { perf_quality_mode: DlssPerfQualityMode::Performance, ..default() },
            Msaa::Off,
        ));
    } else {
        info!("DLSS not supported, rendering at full resolution");
    }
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
