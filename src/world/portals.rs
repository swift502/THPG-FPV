//! Invisible squares, upright or flat (facing up). Each pair goes from A to B and optionally back. What goes in at the
//! front of one comes out at the front of the other, at its centre, with its motion and attitude turned as the
//! openings are: one rotation, whichever way they face.
//! The drone and the free camera cross them by the same square test; the menu's Free camera can teleport turns the
//! latter's travel off. libfpv isn't told of them, so a surface inside an opening stays solid.

use std::f32::consts::PI;

use bevy::{
    camera_controller::free_camera::{FreeCameraState, run_freecamera_controller},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::paths;

pub fn plugin(app: &mut App) {
    app.insert_resource(Portals::load())
        .init_resource::<PortalSettings>()
        .add_systems(
            RunFixedMainLoop,
            fly_through.after(run_freecamera_controller),
        );
}

#[derive(Resource)]
pub struct PortalSettings {
    /// Whether the free camera goes through portals, as the drone does.
    pub free_camera: bool,
}

impl Default for PortalSettings {
    fn default() -> Self {
        Self { free_camera: true }
    }
}

/// `portals.json`.
#[derive(Resource, Serialize, Deserialize)]
pub struct Portals(pub Vec<Link>);

#[derive(Serialize, Deserialize)]
pub struct Link {
    pub size: f32,
    #[serde(default)]
    pub one_way: bool,
    pub ends: [End; 2],
}

impl Link {
    fn directions(&self) -> impl Iterator<Item = (&End, &End, f32)> {
        let [a, b] = &self.ends;
        [(a, b, self.size), (b, a, self.size)]
            .into_iter()
            .take(if self.one_way { 1 } else { 2 })
    }
}

/// Local -Z points out. Yaw is in degrees around world Y; a flat end is tipped back to face the sky.
#[derive(Serialize, Deserialize)]
pub struct End {
    pub zone: String,
    pub position: [f32; 3],
    pub yaw: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flat: bool,
}

impl End {
    pub fn pose(&self) -> Transform {
        let tilt = if self.flat { PI / 2.0 } else { 0.0 };
        Transform::from_translation(self.position.into()).with_rotation(
            Quat::from_rotation_y(self.yaw.to_radians()) * Quat::from_rotation_x(tilt),
        )
    }
}

impl Portals {
    const FILE: &str = "portals.json";

    fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/portals.json"))
    }

    pub fn save(&self) -> std::io::Result<()> {
        paths::write_json(Self::FILE, self)
    }

    pub fn directions(&self) -> impl Iterator<Item = (&End, &End, f32)> {
        self.0.iter().flat_map(Link::directions)
    }

    /// The first opening entered from its front on the way between two points.
    pub fn crossing(&self, from: Vec3, to: Vec3) -> Option<Crossing> {
        self.directions()
            .filter_map(|(entry, exit, size)| {
                let entry = entry.pose();
                // seen from the opening, whose front is -Z
                let local = |p: Vec3| entry.rotation.inverse() * (p - entry.translation);
                let (a, b) = (local(from), local(to));
                if a.z >= 0.0 || b.z < 0.0 {
                    return None;
                }
                let at = a.z / (a.z - b.z);
                let hit = a.lerp(b, at).truncate().abs().max_element();
                (hit <= size * 0.5).then(|| Crossing {
                    at,
                    exit: exit.pose(),
                    // into the entry is out of the exit
                    turn: exit.pose().rotation
                        * Quat::from_rotation_y(PI)
                        * entry.rotation.inverse(),
                })
            })
            .min_by(|a, b| a.at.total_cmp(&b.at))
    }

    fn cross(&self, from: Vec3, eye: Transform) -> Option<Transform> {
        let Crossing { at, exit, turn } = self.crossing(from, eye.translation)?;
        // Keep only the movement after the crossing, starting at the exit centre.
        let rest = (eye.translation - from) * (1.0 - at);
        Some(
            Transform::from_translation(exit.translation + turn * rest)
                .with_rotation(turn * eye.rotation),
        )
    }
}

/// A way through a pair.
pub struct Crossing {
    /// How far along the movement, 0 to 1.
    at: f32,
    pub exit: Transform,
    /// Turns velocities and attitudes from the entry's side to the exit's.
    pub turn: Quat,
}

/// Metres the free camera gets away from an exit before it can travel again.
const REARM: f32 = 0.5;

/// The controller moved the eye. GlobalTransform still holds last frame's pose. `left`: the exit it came out of last,
/// until it is [`REARM`] away: Q still sinks after a flat portal, straight back in.
fn fly_through(
    portals: Res<Portals>,
    settings: Res<PortalSettings>,
    camera: Single<(&GlobalTransform, &mut Transform, &mut FreeCameraState), With<Camera3d>>,
    mut left: Local<Option<Vec3>>,
) {
    let (previous, mut eye, mut state) = camera.into_inner();
    if !settings.free_camera || !state.enabled || state.velocity == Vec3::ZERO {
        return;
    }
    if left.is_some_and(|exit| exit.distance(eye.translation) < REARM) {
        return;
    }
    *left = None;
    if let Some(next) = portals.cross(previous.translation(), *eye) {
        *left = Some(next.translation);
        let (yaw, pitch, _) = next.rotation.to_euler(EulerRot::YXZ);
        state.yaw = yaw;
        state.pitch = pitch;
        *eye = next.with_rotation(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(x: f32, one_way: bool) -> Link {
        let end = |z, yaw| End {
            zone: String::new(),
            position: [x, 0., z],
            yaw,
            flat: false,
        };
        Link {
            size: 4.,
            one_way,
            ends: [end(0., 0.), end(20., 90.)],
        }
    }

    #[test]
    fn one_way_exit_is_inert() {
        let mut pairs = Portals(vec![pair(0., true), pair(30., false)]);
        assert_eq!(pairs.directions().count(), 3);
        let from = Vec3::new(1., 1., -3.);
        let to = Vec3::new(1., 1., 3.);
        let Crossing { exit, turn, .. } = pairs.crossing(from, to).unwrap();
        assert_eq!(exit.translation, Vec3::Z * 20.);
        assert!((turn * Vec3::Z).distance(Vec3::NEG_X) < 1e-5);
        assert!((turn * Vec3::X).distance(Vec3::Z) < 1e-5);
        let eye = pairs.cross(from, Transform::from_translation(to)).unwrap();
        assert!(eye.translation.distance(exit.translation - Vec3::X * 3.) < 1e-5);

        let front = exit.translation - Vec3::X;
        let back = exit.translation + Vec3::X;
        assert!(pairs.crossing(front, back).is_none());
        assert!(
            pairs
                .cross(front, Transform::from_translation(back))
                .is_none()
        );
        pairs.0[0].one_way = false;
        assert!(
            pairs
                .cross(front, Transform::from_translation(back))
                .is_some()
        );
    }

    #[test]
    fn both_ways_start_at_the_centre_and_rotate_the_remaining_motion() {
        let pairs = Portals(vec![pair(0., false)]);
        for (a, b, size) in pairs.directions() {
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
