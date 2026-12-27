//! Upright, invisible squares. Each pair goes from A to B and optionally back.
//! libfpv handles two-way links. Other crossings use the same square test as the free camera, whose travel the menu's
//! Free camera can teleport turns off.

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

/// `FPV_MAX_PORTAL_LINKS` in libfpv.h.
const MAX_NATIVE: usize = 16;

impl Link {
    fn directions(&self) -> impl Iterator<Item = (&End, &End, f32)> {
        let [a, b] = &self.ends;
        [(a, b, self.size), (b, a, self.size)]
            .into_iter()
            .take(if self.one_way { 1 } else { 2 })
    }

    /// Whether libfpv takes the link at `index`: it has no one-way links, whose way back must not exist.
    fn native(&self, index: usize) -> bool {
        !self.one_way && index < MAX_NATIVE
    }
}

/// Local -Z points out. Yaw is in degrees around world Y.
#[derive(Serialize, Deserialize)]
pub struct End {
    pub zone: String,
    pub position: [f32; 3],
    pub yaw: f32,
}

impl End {
    pub fn pose(&self) -> Transform {
        Transform::from_translation(self.position.into())
            .with_rotation(Quat::from_rotation_y(self.yaw.to_radians()))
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

    pub fn native_links(&self) -> impl Iterator<Item = &Link> {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(i, link)| link.native(i).then_some(link))
    }

    /// libfpv numbers only the links it was given, in submission order.
    pub fn exit(&self, entered: i32) -> Option<&End> {
        let side = usize::try_from(entered).ok()?;
        Some(&self.native_links().nth(side / 2)?.ends[1 - side % 2])
    }

    /// Sweep the drone centre between ticks for links libfpv cannot represent.
    pub fn drone_crossing(&self, from: Vec3, to: Vec3) -> Option<(Transform, Quat)> {
        let directions = self
            .0
            .iter()
            .enumerate()
            .filter(|(i, link)| !link.native(*i))
            .flat_map(|(_, link)| link.directions());
        let (_, exit, turn) = crossing(directions, from, to)?;
        Some((exit, turn))
    }

    fn cross(&self, from: Vec3, eye: Transform) -> Option<Transform> {
        let (t, exit, turn) = crossing(self.directions(), from, eye.translation)?;
        // Keep only the movement after the crossing, starting at the exit centre.
        let rest = (eye.translation - from) * (1.0 - t);
        Some(
            Transform::from_translation(exit.translation + turn * rest)
                .with_rotation(turn * eye.rotation),
        )
    }
}

fn crossing<'a>(
    directions: impl Iterator<Item = (&'a End, &'a End, f32)>,
    from: Vec3,
    to: Vec3,
) -> Option<(f32, Transform, Quat)> {
    let (t, entry, exit) = directions
        .filter_map(|(entry, exit, size)| {
            let entry = entry.pose();
            let normal = entry.forward();
            let a = normal.dot(from - entry.translation);
            let b = normal.dot(to - entry.translation);
            if a <= 0.0 || b > 0.0 {
                return None;
            }
            let t = a / (a - b);
            let hit = entry.rotation.inverse() * (from.lerp(to, t) - entry.translation);
            (hit.truncate().abs().max_element() <= size * 0.5).then_some((t, entry, exit))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let exit = exit.pose();
    let turn = exit.rotation * Quat::from_rotation_y(PI) * entry.rotation.inverse();
    Some((t, exit, turn))
}

/// The controller moved the eye. GlobalTransform still holds last frame's pose.
fn fly_through(
    portals: Res<Portals>,
    settings: Res<PortalSettings>,
    camera: Single<(&GlobalTransform, &mut Transform, &mut FreeCameraState), With<Camera3d>>,
) {
    let (previous, mut eye, mut state) = camera.into_inner();
    if !settings.free_camera || !state.enabled || state.velocity == Vec3::ZERO {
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

    fn pair(x: f32, one_way: bool) -> Link {
        let end = |z, yaw| End {
            zone: String::new(),
            position: [x, 0., z],
            yaw,
        };
        Link {
            size: 4.,
            one_way,
            ends: [end(0., 0.), end(20., 90.)],
        }
    }

    #[test]
    fn one_way_exit_is_inert_and_native_indices_stay_paired() {
        let mut pairs = Portals(vec![pair(0., true), pair(30., false)]);
        assert_eq!(pairs.directions().count(), 3);
        assert_eq!(pairs.exit(0).unwrap().position, [30., 0., 20.]);
        assert_eq!(pairs.exit(1).unwrap().position, [30., 0., 0.]);
        assert!(pairs.exit(2).is_none());
        let from = Vec3::new(1., 1., -3.);
        let to = Vec3::new(1., 1., 3.);
        let (exit, turn) = pairs.drone_crossing(from, to).unwrap();
        assert_eq!(exit.translation, Vec3::Z * 20.);
        assert!((turn * Vec3::Z).distance(Vec3::NEG_X) < 1e-5);
        assert!((turn * Vec3::X).distance(Vec3::Z) < 1e-5);
        let eye = pairs.cross(from, Transform::from_translation(to)).unwrap();
        assert!(eye.translation.distance(exit.translation - Vec3::X * 3.) < 1e-5);

        let front = exit.translation - Vec3::X;
        let back = exit.translation + Vec3::X;
        assert!(pairs.drone_crossing(front, back).is_none());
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
        assert_eq!(pairs.exit(1).unwrap().position, [0.; 3]);
        assert!(pairs.drone_crossing(from, to).is_none());
    }

    #[test]
    fn extra_pairs_beyond_the_native_limit_still_work() {
        let pairs = Portals((0..17).map(|i| pair(i as f32 * 10., false)).collect());
        assert_eq!(pairs.native_links().count(), 16);
        let at = Vec3::X * 160.;
        assert!(pairs.drone_crossing(at - Vec3::Z, at + Vec3::Z).is_some());
    }

    #[test]
    fn both_ways_start_at_the_centre_and_rotate_the_remaining_motion() {
        let pairs = Portals(vec![pair(0., false)]);
        assert!(pairs.exit(-1).is_none());
        assert!(pairs.exit(2).is_none());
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
