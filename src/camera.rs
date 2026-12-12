//! Free-fly camera with auto exposure, tonemapping and bloom.

use bevy::{
    camera_controller::free_camera::{FreeCamera, FreeCameraPlugin},
    core_pipeline::tonemapping::Tonemapping,
    light::AtmosphereEnvironmentMapLight,
    pbr::AtmosphereSettings,
    post_process::{auto_exposure::AutoExposure, bloom::Bloom},
    prelude::*,
};

use crate::world::{spawn_point, WorldManifest};

pub fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin).add_systems(Startup, setup);
}

fn setup(mut commands: Commands, manifest: Res<WorldManifest>) {
    let spawn = spawn_point(&manifest);
    let transform = start_view().unwrap_or_else(|| {
        Transform::from_translation(spawn + Vec3::new(0.0, 6.0, 0.0))
            .looking_at(spawn + Vec3::new(40.0, 4.0, 40.0), Vec3::Y)
    });
    commands.spawn((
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
        // Bevy's default -8..=8 EV range can't reach real sunlight (~EV 13).
        AutoExposure {
            range: 0.0..=18.0,
            ..default()
        },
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
