//! Invisible two-way squares. libfpv handles the drone. The free camera uses the
//! same front-to-front transform and exits from the centre.

use bevy::{
    camera_controller::free_camera::{FreeCameraState, run_freecamera_controller},
    prelude::*,
};
use serde::Deserialize;
use std::f32::consts::PI;

use crate::paths;

pub fn plugin(app: &mut App) {
    app.insert_resource(Portals::load()).add_systems(
        RunFixedMainLoop,
        fly_through.after(run_freecamera_controller),
    );
}

#[derive(Resource, Deserialize)]
#[cfg_attr(feature = "dev", derive(serde::Serialize))]
pub struct Portals(pub [Link; 3]);

#[derive(Deserialize)]
#[cfg_attr(feature = "dev", derive(serde::Serialize))]
pub struct Link {
    pub size: f32,
    pub ends: [End; 2],
}

/// World position and angles in degrees. Local -Z points out, yaw is around world Y.
#[derive(Deserialize)]
#[cfg_attr(feature = "dev", derive(serde::Serialize))]
pub struct End {
    pub zone: String,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

impl End {
    pub fn pose(&self) -> Transform {
        Transform::from_translation(self.position.into()).with_rotation(
            Quat::from_rotation_y(self.yaw.to_radians())
                * Quat::from_rotation_x(self.pitch.to_radians()),
        )
    }
}

impl Portals {
    pub const FILE: &str = "portals.json";

    fn load() -> Self {
        const DEFAULT: &str = include_str!("../../data/portals.json");
        serde_json::from_str(&paths::read_data(Self::FILE, DEFAULT)).unwrap_or_else(|e| {
            error!("portals.json: {e}");
            serde_json::from_str(DEFAULT).unwrap()
        })
    }

    pub fn directions(&self) -> impl Iterator<Item = (&End, &End, f32)> {
        self.0.iter().flat_map(|link| {
            let [a, b] = &link.ends;
            [(a, b, link.size), (b, a, link.size)]
        })
    }

    /// libfpv numbers the side entered as 2 * link + side.
    pub fn exit(&self, entered: i32) -> Option<&End> {
        let side = usize::try_from(entered).ok()?;
        Some(&self.0.get(side / 2)?.ends[1 - side % 2])
    }

    fn cross(&self, from: Vec3, eye: Transform) -> Option<Transform> {
        let (t, entry, exit) = self
            .directions()
            .filter_map(|(entry, exit, size)| {
                let entry = entry.pose();
                let normal = entry.forward();
                let a = normal.dot(from - entry.translation);
                let b = normal.dot(eye.translation - entry.translation);
                if a <= 0.0 || b > 0.0 {
                    return None;
                }
                let t = a / (a - b);
                let hit =
                    entry.rotation.inverse() * (from.lerp(eye.translation, t) - entry.translation);
                (hit.truncate().abs().max_element() <= size * 0.5).then_some((t, entry, exit))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        let exit = exit.pose();
        let turn = exit.rotation * Quat::from_rotation_y(PI) * entry.rotation.inverse();
        // Keep only the movement after the crossing, starting at the exit centre.
        let rest = (eye.translation - from) * (1.0 - t);
        Some(
            Transform::from_translation(exit.translation + turn * rest)
                .with_rotation(turn * eye.rotation),
        )
    }
}

/// The controller moved the eye. GlobalTransform still holds last frame's pose.
fn fly_through(
    portals: Res<Portals>,
    camera: Single<(&GlobalTransform, &mut Transform, &mut FreeCameraState), With<Camera3d>>,
) {
    let (previous, mut eye, mut state) = camera.into_inner();
    if !state.enabled || state.velocity == Vec3::ZERO {
        return;
    }
    if let Some(next) = portals.cross(previous.translation(), *eye) {
        let (yaw, pitch, _) = next.rotation.to_euler(EulerRot::YXZ);
        state.yaw = yaw;
        state.pitch = pitch;
        *eye = next.with_rotation(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways_start_at_the_centre_and_rotate_the_remaining_motion() {
        let pairs: Portals = serde_json::from_str(include_str!("../../data/portals.json")).unwrap();
        assert!(pairs.exit(-1).is_none());
        assert!(pairs.exit(6).is_none());
        for (i, (a, b, size)) in pairs.directions().enumerate() {
            assert_eq!(pairs.exit(i as i32).unwrap().position, b.position);
            let entry = a.pose();
            let exit = b.pose();
            // The plane hit is off-centre in both axes. Travel half a metre sideways after it.
            let step = Vec3::new(0.5, 0.0, 1.0);
            let hit = Vec3::new(size * 0.4, -size * 0.35, 0.);
            let from = entry.transform_point(hit - step);
            let to = Transform::from_translation(entry.transform_point(hit + step))
                .with_rotation(entry.rotation * Quat::from_rotation_y(PI));
            let out = pairs.cross(from, to).unwrap();
            assert!(
                out.translation
                    .distance(exit.transform_point(Vec3::new(-0.5, 0., -1.)))
                    < 0.001
            );
            assert!(out.rotation.dot(exit.rotation).abs() > 0.99999);
            assert!(
                pairs
                    .cross(to.translation, Transform::from_translation(from))
                    .is_none()
            );
            let outside = entry.transform_point(Vec3::X * size);
            assert!(
                pairs
                    .cross(
                        outside + *entry.forward(),
                        Transform::from_translation(outside - *entry.forward())
                    )
                    .is_none()
            );
        }
    }
}
