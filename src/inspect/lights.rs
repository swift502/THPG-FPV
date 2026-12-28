//! The light editor: place lights, change their type, move and delete them. The nearest one is selected. A new light
//! goes where the crosshair hits. Lighting is rebaked when the mode closes.

use bevy::prelude::*;

use super::{
    Inspect, Mode, Readout,
    select::{self, Crosshair},
};
use crate::world::lights::{Kind, Light, Lights};

/// How far off the surface a new light sits, metres.
const SURFACE_GAP: f32 = 0.2;
/// How far ahead it goes when the crosshair hits nothing.
const PLACE_DISTANCE: f32 = 2.0;

#[derive(Default)]
pub(super) struct Editor {
    selected: Option<usize>,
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
    mut crosshair: Crosshair,
) {
    let editor = &mut inspect.lights;
    if keys.just_pressed(KeyCode::Digit1) {
        let position = crosshair
            .off_surface(&camera, SURFACE_GAP)
            .unwrap_or(camera.translation + camera.forward() * PLACE_DISTANCE);
        lights.0.push(Light {
            kind: Kind::Point,
            position: position.to_array(),
        });
        editor.moving = false;
        editor.selected = None;
        return;
    }
    if !editor.moving {
        let positions = lights.0.iter().map(|l| l.position.into());
        editor.selected = select::nearest(positions, camera.translation);
    }
    let Some(index) = editor.selected else {
        return;
    };
    if keys.just_pressed(KeyCode::Digit2) {
        let kind = &mut lights.0[index].kind;
        *kind = kind.next();
    }
    if keys.just_pressed(KeyCode::Digit3) {
        editor.moving = !editor.moving;
    }
    if keys.just_pressed(KeyCode::Digit4) {
        lights.0.remove(index);
        editor.moving = false;
        editor.selected = None;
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
    let Some(index) = editor.selected.filter(|&i| i < lights.0.len()) else {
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
    let kind = light.kind.label();
    let [x, y, z] = light.position;
    let help = if editor.moving {
        "MOVE   W/S forward/back   A/D left/right   Q/E down/up   Shift fine   3 release"
    } else {
        "Lighting rebakes when this mode closes"
    };
    let line = format!(
        "Light {} of {}   {kind}\nXYZ  {x:.3}  {y:.3}  {z:.3}\n{help}",
        index + 1,
        lights.0.len(),
    );
    text.0 = Mode::Lights.readout(&line, &inspect.status);
}

/// Markers where the lights are.
pub(super) fn draw(inspect: Res<Inspect>, lights: Res<Lights>, mut gizmos: Gizmos) {
    let editor = &inspect.lights;
    for (index, light) in lights.0.iter().enumerate() {
        let position = Vec3::from(light.position);
        let selected = editor.selected == Some(index);
        let colour = if selected && editor.moving {
            Color::srgb(1.0, 0.45, 0.9)
        } else {
            light.kind.colour().into()
        };
        gizmos.sphere(Isometry3d::from_translation(position), 0.15, colour);
        if selected {
            gizmos.sphere(Isometry3d::from_translation(position), 0.3, colour);
        }
        if let Some(axis) = light.kind.axis() {
            gizmos.arrow(position, position + axis, colour);
        }
    }
}
