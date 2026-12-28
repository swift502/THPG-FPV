//! What the editors share: the surface under the crosshair, picking the nearest thing, moving it, stepping through
//! sound loops, and saving after an edit.

use bevy::{
    ecs::system::SystemParam,
    picking::mesh_picking::ray_cast::{
        MeshRayCast, MeshRayCastSettings, RayCastVisibility, RayMeshHit,
    },
    prelude::*,
};

use crate::{
    paths::{self, Data},
    world::{ShadowProxy, ZoneMesh},
};

/// The map's shown surfaces, ahead of the camera.
#[derive(SystemParam)]
pub(super) struct Crosshair<'w, 's> {
    ray_cast: MeshRayCast<'w, 's>,
    meshes: Query<'w, 's, (), (With<ZoneMesh>, Without<ShadowProxy>)>,
}

impl Crosshair<'_, '_> {
    /// The mesh under the crosshair, and where.
    pub fn hit(&mut self, camera: &Transform) -> Option<(Entity, RayMeshHit)> {
        let filter = |e: Entity| self.meshes.contains(e);
        let settings = MeshRayCastSettings::default()
            // hidden zones stay extracted for pipeline warmup
            .with_visibility(RayCastVisibility::Visible)
            .with_filter(&filter);
        let ray = Ray3d::new(camera.translation, camera.forward());
        self.ray_cast.cast_ray(ray, &settings).first().cloned()
    }

    /// A point `gap` metres off the surface under the crosshair, on the side it's seen from.
    pub fn off_surface(&mut self, camera: &Transform, gap: f32) -> Option<Vec3> {
        let (_, hit) = self.hit(camera)?;
        let normal = hit.normal.normalize_or_zero();
        let away = normal.dot(*camera.forward()) > 0.0;
        Some(hit.point + if away { -normal } else { normal } * gap)
    }
}

/// The index of the nearest of `positions`.
pub(super) fn nearest(positions: impl Iterator<Item = Vec3>, eye: Vec3) -> Option<usize> {
    positions
        .enumerate()
        .map(|(i, p)| (eye.distance_squared(p), i))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// The loop after `current` in the converted `sounds/<group>`, by name; the first if `current` isn't one of them.
/// `None` if there are none.
pub(super) fn next_loop(group: &str, current: &str) -> Option<String> {
    let dir = std::fs::read_dir(paths::assets().join("sounds").join(group)).ok()?;
    let mut names: Vec<String> = dir
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".mp3").map(str::to_owned))
        .collect();
    names.sort();
    let next = names
        .iter()
        .position(|n| n == current)
        .map_or(0, |at| at + 1);
    names.into_iter().cycle().nth(next)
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
pub(super) fn save_edits<T: Resource + Data>(
    edited: Res<T>,
    mut dirty: Local<bool>,
    exit: MessageReader<AppExit>,
    mut inspect: ResMut<super::Inspect>,
) {
    let changed = edited.is_changed() && !edited.is_added();
    *dirty |= changed;
    if !*dirty || (changed && exit.is_empty()) {
        return;
    }
    *dirty = false;
    inspect.status = match edited.save() {
        Ok(()) => String::new(),
        Err(e) => {
            error!("saving {}: {e}", T::FILE.name);
            format!("Couldn't save {}: {e}", T::FILE.name)
        }
    };
}
