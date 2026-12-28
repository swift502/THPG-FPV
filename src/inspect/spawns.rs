//! The spawn editor, for the segment the camera is in: 1 puts its spawn point under the crosshair, facing the way
//! the camera does, 2 saves the camera as the view spawn selection shows it from, 3 removes both.

use bevy::prelude::*;

use super::{Inspect, Mode, Readout, select::Crosshair};
use crate::world::{
    spawns::{Point, Spawns, View},
    zones::{CurrentZone, Segments},
};

/// How far off the surface the spawn point sits, metres.
const SURFACE_GAP: f32 = 0.1;

#[allow(clippy::too_many_arguments)]
pub(super) fn edit(
    mut inspect: ResMut<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&Transform, With<Camera3d>>,
    current: Res<CurrentZone>,
    segments: Res<Segments>,
    mut spawns: ResMut<Spawns>,
    mut crosshair: Crosshair,
    mut text: Single<&mut Text, With<Readout>>,
) {
    let Some(here) = current.0 else {
        text.0 = Mode::Spawns.readout("no cell grid, so no zone", "");
        return;
    };
    let zone = &segments.names[here];
    let (yaw, pitch, _) = camera.rotation.to_euler(EulerRot::YXZ);
    if keys.just_pressed(KeyCode::Digit1) {
        match crosshair.off_surface(&camera, SURFACE_GAP) {
            Some(position) => {
                spawns.0.entry(zone.clone()).or_default().spawn = Some(Point {
                    position: position.to_array(),
                    yaw: yaw.to_degrees(),
                });
                inspect.status.clear();
            }
            None => inspect.status = "Nothing under the crosshair".into(),
        }
    }
    if keys.just_pressed(KeyCode::Digit2) {
        spawns.0.entry(zone.clone()).or_default().view = Some(View {
            position: camera.translation.to_array(),
            yaw: yaw.to_degrees(),
            pitch: pitch.to_degrees(),
        });
    }
    // `contains_key` first: any mutable access counts as a change, which saves
    if keys.just_pressed(KeyCode::Digit3) && spawns.0.contains_key(zone) {
        spawns.0.shift_remove(zone);
    }
    let entry = spawns.0.get(zone).copied().unwrap_or_default();
    let set = |on: bool| if on { "set" } else { "none" };
    let line = format!(
        "Zone {}   spawn point: {}   view: {}",
        zone.trim_start_matches("Z_"),
        set(entry.spawn.is_some()),
        set(entry.view.is_some()),
    );
    text.0 = Mode::Spawns.readout(&line, &inspect.status);
}

/// Every segment's spawn point (green, with its heading) and view point (blue), shown only in the editor.
pub(super) fn draw(spawns: Res<Spawns>, mut gizmos: Gizmos) {
    for entry in spawns.0.values() {
        if let Some(spawn) = entry.spawn {
            let position = Vec3::from(spawn.position);
            let colour = Color::srgb(0.2, 1.0, 0.4);
            let heading = Quat::from_rotation_y(spawn.yaw.to_radians()) * Vec3::NEG_Z;
            gizmos.sphere(Isometry3d::from_translation(position), 0.15, colour);
            gizmos.arrow(position, position + heading, colour);
        }
        if let Some(view) = entry.view {
            let position = Vec3::from(view.position);
            let colour = Color::srgb(0.3, 0.6, 1.0);
            gizmos.sphere(Isometry3d::from_translation(position), 0.15, colour);
            gizmos.arrow(position, position + *view.camera().forward(), colour);
        }
    }
}
