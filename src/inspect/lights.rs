//! The light editor (L): place point and spot lights, move, flip and delete them. L selects the nearest one and Tab
//! cycles. A new light goes where the crosshair hits. Lighting is rebaked when the mode closes.

use bevy::{
    picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility},
    prelude::*,
};

use super::{
    Inspect, Mode, Readout,
    select::{self, Selection},
};
use crate::world::{
    ShadowProxy, ZoneMesh,
    lights::{Kind, Light, Lights},
};

/// How far off the surface a new light sits, metres.
const SURFACE_GAP: f32 = 0.2;
/// How far ahead it goes when the crosshair hits nothing.
const PLACE_DISTANCE: f32 = 2.0;

#[derive(Default)]
pub(super) struct Editor {
    selection: Selection,
    moving: bool,
}

impl Editor {
    pub fn moving(&self) -> bool {
        self.moving
    }
}

/// Pick before the free camera controller reads the same keys.
pub(super) fn select(
    mut inspect: ResMut<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&Transform, With<Camera3d>>,
    mut lights: ResMut<Lights>,
    mut ray_cast: MeshRayCast,
    meshes: Query<(), (With<ZoneMesh>, Without<ShadowProxy>)>,
) {
    let editor = &mut inspect.lights;
    for (key, kind) in [
        (KeyCode::Digit1, Kind::Point),
        (KeyCode::Digit2, Kind::Spot),
    ] {
        if keys.just_pressed(key) {
            let ray = Ray3d::new(camera.translation, camera.forward());
            let position = place(ray, &mut ray_cast, &meshes);
            lights.0.push(Light {
                kind,
                position: position.to_array(),
                up: false,
            });
            editor.moving = false;
            editor.selection.clear();
            return;
        }
    }
    let cycle = keys.just_pressed(KeyCode::Tab);
    if !editor.moving || cycle {
        let positions = lights.0.iter().map(|l| l.position.into());
        editor
            .selection
            .update(positions, camera.translation, cycle);
    }
    let Some(index) = editor.selection.target else {
        return;
    };
    if keys.just_pressed(KeyCode::Digit3) {
        editor.moving = !editor.moving;
    }
    if keys.just_pressed(KeyCode::Digit4) && lights.0[index].kind == Kind::Spot {
        lights.0[index].up ^= true;
    }
    if keys.just_pressed(KeyCode::Digit5) {
        lights.0.remove(index);
        editor.moving = false;
        editor.selection.clear();
    }
}

/// Just off the first surface along `ray`, on the side it's seen from.
fn place(
    ray: Ray3d,
    ray_cast: &mut MeshRayCast,
    meshes: &Query<(), (With<ZoneMesh>, Without<ShadowProxy>)>,
) -> Vec3 {
    let filter = |e: Entity| meshes.contains(e);
    let settings = MeshRayCastSettings::default()
        .with_visibility(RayCastVisibility::Visible)
        .with_filter(&filter);
    match ray_cast.cast_ray(ray, &settings).first() {
        Some((_, hit)) => {
            let normal = hit.normal.normalize_or_zero();
            let towards = if normal.dot(*ray.direction) > 0.0 {
                -normal
            } else {
                normal
            };
            hit.point + towards * SURFACE_GAP
        }
        None => ray.get_point(PLACE_DISTANCE),
    }
}

pub(super) fn edit(
    inspect: Res<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    camera: Single<&Transform, With<Camera3d>>,
    mut lights: ResMut<Lights>,
    mut text: Single<&mut Text, With<Readout>>,
) {
    let editor = &inspect.lights;
    let header = Mode::Lights.header();
    let Some(index) = editor
        .selection
        .target
        .filter(|&index| index < lights.0.len())
    else {
        text.0 = Mode::Lights.readout("", &inspect.status);
        return;
    };
    if editor.moving {
        let input = select::axes(&keys);
        if input != Vec3::ZERO {
            let dt = select::step(&keys, &time);
            select::move_by(&mut lights.0[index].position, &camera, input, dt);
        }
    }
    let light = &lights.0[index];
    let kind = match light.kind {
        Kind::Point => "point",
        Kind::Spot if light.up => "spot, shining up",
        Kind::Spot => "spot, shining down",
    };
    let [x, y, z] = light.position;
    let help = if editor.moving {
        "MOVE   W/S forward/back   A/D left/right   Q/E down/up   Shift fine   3 release"
    } else {
        "Lighting rebakes when this mode closes"
    };
    text.0 = format!(
        "{header}\nLight {} of {}   {kind}\nXYZ  {x:.3}  {y:.3}  {z:.3}\n{help}",
        index + 1,
        lights.0.len(),
    );
    if !inspect.status.is_empty() {
        text.0.push_str(&format!("\n{}", inspect.status));
    }
}

/// Markers where the lights are, shown only in the editor.
pub(super) fn draw(inspect: Res<Inspect>, lights: Res<Lights>, mut gizmos: Gizmos) {
    if inspect.mode != Some(Mode::Lights) {
        return;
    }
    let editor = &inspect.lights;
    for (index, light) in lights.0.iter().enumerate() {
        let position = Vec3::from(light.position);
        let selected = editor.selection.target == Some(index);
        let colour = if selected && editor.moving {
            Color::srgb(1.0, 0.45, 0.9)
        } else {
            light.colour().into()
        };
        gizmos.sphere(Isometry3d::from_translation(position), 0.15, colour);
        if selected {
            gizmos.sphere(Isometry3d::from_translation(position), 0.3, colour);
        }
        if let Some(axis) = light.axis() {
            gizmos.arrow(position, position + axis, colour);
        }
    }
}
