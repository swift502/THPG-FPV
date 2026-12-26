//! The water sound editor (N): points where a water loop is heard (`world::water_sounds`). 1 places one at the
//! camera, 2 gives the selected one the next loop, 3 deletes it, 4 types its radius (Enter sets it, Esc cancels).
//! The nearest one is selected and Tab cycles.

use bevy::{
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
};

use super::{Inspect, Mode, Readout, select::Selection};
use crate::{
    paths,
    world::water_sounds::{WaterSound, WaterSounds},
};

/// The radius a new sound starts with, metres.
const DEFAULT_RADIUS: f32 = 15.0;
/// The largest radius there is to type.
const MAX_RADIUS: f32 = 1000.0;

#[derive(Default)]
pub(super) struct Editor {
    selection: Selection,
}

/// The radius being typed. The app's other key bindings are paused meanwhile (see [`crate::ui::menu::Typing`]).
#[derive(Resource, Default)]
pub struct RadiusEntry(Option<String>);

impl RadiusEntry {
    pub fn typing(&self) -> bool {
        self.0.is_some()
    }
}

/// The water loops there are to pick from, sorted.
fn loops() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(paths::assets().join("sounds").join("water")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".mp3").map(str::to_owned))
        .collect();
    names.sort();
    names
}

/// Collects the typed radius. Runs before [`edit`] and always drains the keyboard messages, so the 4 that
/// starts an entry isn't typed into it.
pub(super) fn text_entry(
    mut input: MessageReader<KeyboardInput>,
    mut inspect: ResMut<Inspect>,
    mut entry: ResMut<RadiusEntry>,
    mut sounds: ResMut<WaterSounds>,
) {
    if inspect.mode != Some(Mode::Water) || !entry.typing() {
        if entry.typing() {
            entry.0 = None;
        }
        input.clear();
        return;
    }
    for e in input.read().filter(|e| e.state == ButtonState::Pressed) {
        let Some(typed) = &mut entry.0 else { break };
        match &e.logical_key {
            Key::Enter => {
                let radius = typed.parse::<f32>().ok();
                let index = inspect.water.selection.target;
                match (radius, index.filter(|&i| i < sounds.0.len())) {
                    (Some(r), Some(i)) if r > 0.0 => {
                        sounds.0[i].radius = r.min(MAX_RADIUS);
                        inspect.status.clear();
                    }
                    _ => inspect.status = "radius unchanged".into(),
                }
                entry.0 = None;
            }
            Key::Escape => entry.0 = None,
            Key::Backspace => {
                typed.pop();
            }
            _ => {
                if let Some(t) = &e.text {
                    // a comma is a decimal point on many keyboards
                    typed.extend(
                        t.chars()
                            .map(|c| if c == ',' { '.' } else { c })
                            .filter(|&c| c.is_ascii_digit() || c == '.'),
                    );
                }
            }
        }
    }
}

pub(super) fn edit(
    mut inspect: ResMut<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&Transform, With<Camera3d>>,
    mut sounds: ResMut<WaterSounds>,
    mut entry: ResMut<RadiusEntry>,
    mut text: Single<&mut Text, With<Readout>>,
) {
    let eye = camera.translation;
    let editor = &mut inspect.water;
    // the keys are the radius's while it is typed, and so is the selection
    if !entry.typing() {
        let cycle = keys.just_pressed(KeyCode::Tab);
        let positions = sounds.0.iter().map(|w| w.position.into());
        editor.selection.update(positions, eye, cycle);
        if keys.just_pressed(KeyCode::Digit1) {
            match loops().into_iter().next() {
                Some(sound) => {
                    sounds.0.push(WaterSound {
                        position: eye.to_array(),
                        radius: DEFAULT_RADIUS,
                        sound,
                    });
                    editor.selection.clear();
                }
                None => inspect.status = "no water loops in assets: run the conversion".into(),
            }
        } else if let Some(index) = editor.selection.target.filter(|&i| i < sounds.0.len()) {
            if keys.just_pressed(KeyCode::Digit2) {
                let names = loops();
                if !names.is_empty() {
                    let at = names.iter().position(|n| *n == sounds.0[index].sound);
                    let next = at.map_or(0, |at| (at + 1) % names.len());
                    sounds.0[index].sound = names[next].clone();
                }
            }
            if keys.just_pressed(KeyCode::Digit3) {
                sounds.0.remove(index);
                editor.selection.clear();
            } else if keys.just_pressed(KeyCode::Digit4) {
                entry.0 = Some(String::new());
            }
        }
    }

    let target = inspect.water.selection.target;
    let line = match target.and_then(|i| sounds.0.get(i)) {
        Some(w) => format!(
            "Sound {} of {}   {}   radius {} m   distance {:.1} m",
            target.map_or(0, |i| i + 1),
            sounds.0.len(),
            w.sound,
            w.radius,
            eye.distance(w.position.into()),
        ),
        None => "No water sounds".into(),
    };
    let help = match &entry.0 {
        Some(typed) => format!("Radius in metres, Enter to set, Esc to cancel\n> {typed}_"),
        None => "1 places a sound at the camera".into(),
    };
    text.0 = Mode::Water.readout(&format!("{line}\n{help}"), &inspect.status);
}

/// The sounds and the selected one's reach, shown only in the editor.
pub(super) fn draw(inspect: Res<Inspect>, sounds: Res<WaterSounds>, mut gizmos: Gizmos) {
    if inspect.mode != Some(Mode::Water) {
        return;
    }
    for (index, water) in sounds.0.iter().enumerate() {
        let centre = Vec3::from(water.position);
        if inspect.water.selection.target == Some(index) {
            let colour = Color::srgb(1.0, 0.45, 0.9);
            gizmos.sphere(centre, 0.3, colour);
            gizmos.sphere(centre, water.radius, colour);
        } else {
            gizmos.sphere(centre, 0.3, Color::srgb(0.2, 0.5, 1.0));
        }
    }
}
