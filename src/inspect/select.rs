//! What the portal and light editors share: picking the nearest thing, moving it, and saving after an edit.

use bevy::prelude::*;

#[derive(Default)]
pub(super) struct Selection {
    pub target: Option<usize>,
}

impl Selection {
    /// Targets the nearest of `positions`.
    pub fn update(&mut self, positions: impl Iterator<Item = Vec3>, eye: Vec3) {
        self.target = positions
            .enumerate()
            .map(|(i, p)| (eye.distance_squared(p), i))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i)| i);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The movement keys: A/D in x, Q/E in y, W/S in z.
pub(super) fn axes(keys: &ButtonInput<KeyCode>) -> Vec3 {
    use KeyCode::*;
    let axis = |plus, minus| f32::from(keys.pressed(plus)) - f32::from(keys.pressed(minus));
    Vec3::new(axis(KeyD, KeyA), axis(KeyE, KeyQ), axis(KeyW, KeyS))
}

/// Seconds of editing this frame; Shift is fine adjustment.
pub(super) fn step(keys: &ButtonInput<KeyCode>, time: &Time) -> f32 {
    let fine = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    time.delta_secs() * if fine { 0.1 } else { 1.0 }
}

/// Camera-relative on the horizontal plane. Only Q/E change height.
pub(super) fn move_by(position: &mut [f32; 3], camera: &Transform, input: Vec3, dt: f32) {
    let right = *camera.right();
    let forward = Vec3::Y.cross(right);
    let delta = input.x * right + input.y * Vec3::Y + input.z * forward;
    *position = (Vec3::from(*position) + delta * (1.5 * dt)).to_array();
}

/// One write per adjustment, including when leaving the editor or quitting mid-move.
pub(super) fn save_edits<R: Resource>(
    write: fn(&R) -> std::io::Result<()>,
) -> impl FnMut(Res<R>, Local<bool>, MessageReader<AppExit>, ResMut<super::Inspect>) {
    move |edited, mut dirty, exit, mut inspect| {
        let changed = edited.is_changed() && !edited.is_added();
        *dirty |= changed;
        if !*dirty || (changed && exit.is_empty()) {
            return;
        }
        *dirty = false;
        inspect.status = match write(&edited) {
            Ok(()) => String::new(),
            Err(e) => {
                error!("saving: {e}");
                format!("Couldn't save: {e}")
            }
        };
    }
}
