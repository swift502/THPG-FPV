//! B selects the nearest end. Tab cycles ends, a number locks it for editing, the same number releases it.

use bevy::prelude::*;

use super::{Inspect, InspectGizmos, Mode, Readout};
use crate::{
    paths,
    world::portals::{Link, Portals},
};

#[derive(Default)]
pub(super) struct Editor {
    target: Option<(usize, usize)>,
    pinned: bool,
    tool: Option<Tool>,
}

impl Editor {
    pub fn active(&self) -> bool {
        self.tool.is_some()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Move,
    Rotate,
    Resize,
}

/// Pick before the free camera controller reads the same keys.
pub(super) fn select(
    mut inspect: ResMut<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&Transform, With<Camera3d>>,
    portals: Res<Portals>,
) {
    let editor = &mut inspect.editor;
    let cycle = keys.just_pressed(KeyCode::Tab);
    if !editor.active() || cycle {
        let mut nearby = Vec::new();
        for (index, link) in portals.0.iter().enumerate() {
            for (side, end) in link.ends.iter().enumerate() {
                nearby.push((
                    camera.translation.distance_squared(end.position.into()),
                    (index, side),
                ));
            }
        }
        nearby.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        let current = nearby
            .iter()
            .position(|&(_, target)| Some(target) == editor.target);
        if cycle && let Some(i) = current {
            editor.target = Some(nearby[(i + 1) % nearby.len()].1);
            editor.pinned = true;
        } else if !editor.active() && (!editor.pinned || current.is_none()) {
            editor.target = nearby.first().map(|&(_, target)| target);
            editor.pinned = false;
        }
    }
    if editor.target.is_none() {
        return;
    }
    for (key, tool) in [
        (KeyCode::Digit1, Tool::Move),
        (KeyCode::Digit2, Tool::Rotate),
        (KeyCode::Digit3, Tool::Resize),
    ] {
        if keys.just_pressed(key) {
            editor.tool = (editor.tool != Some(tool)).then_some(tool);
        }
    }
}

impl Tool {
    fn apply(self, link: &mut Link, side: usize, camera: &Transform, input: Vec3, dt: f32) {
        let end = &mut link.ends[side];
        match self {
            Self::Move => {
                // Camera-relative on the horizontal plane. Only Q/E change height.
                let right = *camera.right();
                let forward = Vec3::Y.cross(right);
                let delta = input.x * right + input.y * Vec3::Y + input.z * forward;
                end.position = (Vec3::from(end.position) + delta * (1.5 * dt)).to_array();
            }
            Self::Rotate => {
                end.yaw -= input.x * 30.0 * dt;
                end.pitch = (end.pitch + input.z * 30.0 * dt).clamp(-90.0, 90.0);
            }
            Self::Resize => link.size = (link.size + input.z * dt).max(0.1),
        }
    }
}

pub(super) fn edit(
    inspect: Res<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    camera: Single<&Transform, With<Camera3d>>,
    mut portals: ResMut<Portals>,
    mut text: Single<&mut Text, With<Readout>>,
    mut gizmos: Gizmos<InspectGizmos>,
) {
    use KeyCode::*;
    let header = Mode::Portals.header();
    let editor = &inspect.editor;
    let Some((index, side)) = editor.target else {
        text.0 = format!("{header}\nNo portals");
        return;
    };
    if let Some(tool) = editor.tool {
        let axis = |plus, minus| f32::from(keys.pressed(plus)) - f32::from(keys.pressed(minus));
        let mut input = Vec3::new(axis(KeyD, KeyA), axis(KeyE, KeyQ), axis(KeyW, KeyS));
        if tool != Tool::Move {
            input.y = 0.0;
        }
        if tool == Tool::Resize {
            input.x = 0.0;
        }
        if input != Vec3::ZERO {
            let speed = if keys.any_pressed([ShiftLeft, ShiftRight]) {
                0.1
            } else {
                1.0
            };
            tool.apply(
                &mut portals.0[index],
                side,
                &camera,
                input,
                time.delta_secs() * speed,
            );
        }
    }
    let link = &portals.0[index];
    let end = &link.ends[side];
    let pose = end.pose();
    let colour = if editor.active() {
        Color::srgb(1.0, 0.8, 0.1)
    } else if side == 1 {
        Color::srgb(1.0, 0.45, 0.9)
    } else {
        Color::srgb(0.1, 0.9, 1.0)
    };
    gizmos.rect(
        Isometry3d::new(pose.translation, pose.rotation),
        Vec2::splat(link.size),
        colour,
    );
    gizmos.arrow(
        pose.translation,
        pose.translation + pose.forward() * (0.25 * link.size),
        colour,
    );
    let help = match editor.tool {
        None => "Free camera   Tab cycles ends",
        Some(Tool::Move) => "MOVE   W/S forward/back   A/D left/right   Q/E down/up   1 release",
        Some(Tool::Rotate) => "ROTATE   W/S pitch   A/D yaw   Roll locked   2 release",
        Some(Tool::Resize) => "RESIZE PAIR   W/S larger/smaller   3 release",
    };
    let [x, y, z] = end.position;
    text.0 = format!(
        "{header}\n{} <-> {}   {:.3} m square\nXYZ  {x:.3}  {y:.3}  {z:.3}     Pitch {:.2}°   Yaw {:.2}°\n{help}",
        end.zone,
        link.ends[1 - side].zone,
        link.size,
        end.pitch,
        end.yaw,
    );
    if editor.active() {
        text.0.push_str("   Shift fine");
    }
    if !inspect.status.is_empty() {
        text.0.push_str(&format!("\n{}", inspect.status));
    }
}

/// One write per adjustment, including when leaving the editor or quitting mid-move.
pub(super) fn save(
    portals: Res<Portals>,
    mut dirty: Local<bool>,
    exit: MessageReader<AppExit>,
    mut inspect: ResMut<Inspect>,
) {
    let changed = portals.is_changed() && !portals.is_added();
    *dirty |= changed;
    if !*dirty || (changed && exit.is_empty()) {
        return;
    }
    *dirty = false;
    let json = serde_json::to_string_pretty(&*portals).unwrap() + "\n";
    inspect.status = match paths::write_data(Portals::FILE, json) {
        Ok(()) => String::new(),
        Err(e) => {
            error!("saving portals.json: {e}");
            format!("Could not save portals.json: {e}")
        }
    };
}
