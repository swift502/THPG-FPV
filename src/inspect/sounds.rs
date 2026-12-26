//! The sound box editor (B): boxes where another ambient loop plays (`world::ambience`). 1 sets one
//! corner of a new box at the camera, 1 again the opposite one. 2 gives the selected box the next
//! loop, 3 deletes it. The box around the camera (else the nearest) is selected and Tab cycles.

use bevy::{prelude::*, shape::Aabb3d};

use super::{Inspect, Mode, Readout, select::Selection};
use crate::{
    paths,
    world::ambience::{SoundBox, SoundBoxes},
};

/// The loop a new box starts with.
const DEFAULT_SOUND: &str = "sk9_bg_dc_museum";

#[derive(Default)]
pub(super) struct Editor {
    selection: Selection,
    /// The first corner of the box being drawn.
    corner: Option<Vec3>,
}

/// The loops there are to pick from, sorted.
fn loops() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(paths::assets().join("sounds").join("ambience")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".mp3").map(str::to_owned))
        .collect();
    names.sort();
    names
}

pub(super) fn edit(
    mut inspect: ResMut<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&Transform, With<Camera3d>>,
    mut boxes: ResMut<SoundBoxes>,
    mut text: Single<&mut Text, With<Readout>>,
) {
    let eye = camera.translation;
    let editor = &mut inspect.sounds;
    let cycle = keys.just_pressed(KeyCode::Tab);
    // the box around the camera before a nearer centre
    let around = boxes.at(eye);
    editor.selection.update(
        boxes
            .0
            .iter()
            .enumerate()
            .map(|(i, b)| if Some(i) == around { eye } else { b.centre() }),
        eye,
        cycle,
    );
    if keys.just_pressed(KeyCode::Digit1) {
        match editor.corner.take() {
            None => editor.corner = Some(eye),
            Some(corner) => {
                boxes.0.push(SoundBox::new(corner, eye, DEFAULT_SOUND));
                editor.selection.clear();
            }
        }
    } else if let Some(index) = editor.selection.target.filter(|&i| i < boxes.0.len()) {
        if keys.just_pressed(KeyCode::Digit2) {
            let names = loops();
            if !names.is_empty() {
                let at = names.iter().position(|n| *n == boxes.0[index].sound);
                let next = at.map_or(0, |at| (at + 1) % names.len());
                boxes.0[index].sound = names[next].clone();
            }
        }
        if keys.just_pressed(KeyCode::Digit3) {
            boxes.0.remove(index);
            editor.selection.clear();
        }
    }

    let selected = editor.selection.target.and_then(|i| boxes.0.get(i));
    let line = match selected {
        Some(b) => format!(
            "Box {} of {}{}   {}",
            editor.selection.target.map_or(0, |i| i + 1),
            boxes.0.len(),
            if b.contains(eye) { " (inside)" } else { "" },
            b.sound
        ),
        None => "No boxes".into(),
    };
    let help = if editor.corner.is_some() {
        "Fly to the opposite corner and press 1"
    } else {
        "1 starts a box at the camera"
    };
    text.0 = Mode::Sounds.readout(&format!("{line}\n{help}"), &inspect.status);
}

/// The boxes, shown only in the editor.
pub(super) fn draw(
    inspect: Res<Inspect>,
    boxes: Res<SoundBoxes>,
    camera: Single<&Transform, With<Camera3d>>,
    mut gizmos: Gizmos,
) {
    if inspect.mode != Some(Mode::Sounds) {
        return;
    }
    let editor = &inspect.sounds;
    let mut outline = |a: Vec3, b: Vec3, colour: Color| {
        gizmos.aabb_3d(
            Aabb3d::new((a + b) / 2.0, (a - b).abs() / 2.0),
            Transform::IDENTITY,
            colour,
        );
    };
    for (index, b) in boxes.0.iter().enumerate() {
        let colour = if editor.selection.target == Some(index) {
            Color::srgb(1.0, 0.45, 0.9)
        } else {
            Color::srgb(0.2, 0.9, 1.0)
        };
        outline(b.min.into(), b.max.into(), colour);
    }
    if let Some(corner) = editor.corner {
        outline(corner, camera.translation, Color::srgb(1.0, 0.85, 0.1));
    }
}
