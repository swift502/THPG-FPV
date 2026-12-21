//! Report mode: bug reports about the targeted surface. 1 (texture / material) or 2 (object) asks for a typed
//! description (Enter saves, Esc cancels) and logs that surface, appending a line to `reports/reports.jsonl` and
//! saving `reports/<id>.png` (in `paths::reports`), taken with the UI and the outlines hidden. While typing, the other
//! controls are paused (see [`crate::ui::menu::Typing`]).
//!
//! Each line identifies the surface the way the converter does: zone, scene
//! object (node checksum), material key, plus the hit point, its UV, the
//! camera pose, the lighting (exposure compensation, sun direction, unlit view) and whether it was the LOD shell.
//! Reproduce a report with THPG_CAM, THPG_EV, THPG_SUN (and THPG_UNLIT) set from its fields.

use std::{io::Write, path::PathBuf};

use bevy::{
    gizmos::config::GizmoConfigStore,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk},
};

use super::{Inspect, InspectGizmos, Mode, Probe, Readout, Target, in_mode};
use crate::{render::camera::ExposureCompensation, render::sky::SunAngles, world::Unlit};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Note>().add_systems(
        Update,
        (text_entry, start.run_if(crate::ui::menu::controls_active))
            .chain()
            .after(Probe)
            .run_if(in_mode(Mode::Report)),
    );
}

/// The reason and the description being typed for it, about the target (frozen meanwhile).
#[derive(Resource, Default)]
pub struct Note(Option<(&'static str, String)>);

impl Note {
    /// A report note is being typed: the app's other key bindings are paused (see [`crate::ui::menu::Typing`]).
    pub fn typing(&self) -> bool {
        self.0.is_some()
    }
}

const REASONS: [(KeyCode, &str); 2] = [
    (KeyCode::Digit1, "texture/material"),
    (KeyCode::Digit2, "object"),
];

/// 1 / 2: start typing the description of a report about the surface under the crosshair.
fn start(keys: Res<ButtonInput<KeyCode>>, mut inspect: ResMut<Inspect>, mut note: ResMut<Note>) {
    let Some(reason) = REASONS
        .iter()
        .find(|(k, _)| keys.just_pressed(*k))
        .map(|(_, r)| *r)
    else {
        return;
    };
    if inspect.target.is_none() {
        inspect.status = "nothing to report".into();
        return;
    }
    note.0 = Some((reason, String::new()));
}

/// Collects the report's description. Always drains the keyboard messages, so the key
/// that opened the prompt isn't typed into it.
#[allow(clippy::too_many_arguments)]
fn text_entry(
    mut commands: Commands,
    mut input: MessageReader<KeyboardInput>,
    mut inspect: ResMut<Inspect>,
    mut note: ResMut<Note>,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    ev: Res<ExposureCompensation>,
    sun: Res<SunAngles>,
    unlit: Res<Unlit>,
    mut text: Single<&mut Text, With<Readout>>,
) {
    let events: Vec<_> = input
        .read()
        .filter(|e| e.state == ButtonState::Pressed)
        .cloned()
        .collect();
    let Some((reason, typed)) = &mut note.0 else {
        return;
    };
    let reason = *reason;
    for e in events {
        match &e.logical_key {
            Key::Enter => {
                let typed = std::mem::take(typed);
                note.0 = None;
                let typed = typed.trim();
                let Some(t) = inspect.target.clone() else {
                    inspect.status = "nothing to report".into();
                    return;
                };
                inspect.status = match write_report(
                    &t,
                    reason,
                    typed,
                    camera.translation(),
                    ev.0,
                    *sun,
                    unlit.0,
                ) {
                    Ok(screenshot) => {
                        commands.run_system_cached_with(capture, screenshot);
                        if typed.is_empty() {
                            format!("reported {} {}: {reason}", t.zone, t.material)
                        } else {
                            format!("reported {} {}: {reason}: {typed}", t.zone, t.material)
                        }
                    }
                    Err(e) => format!("report failed: {e}"),
                };
                return;
            }
            Key::Escape => {
                note.0 = None;
                inspect.status = "report cancelled".into();
                return;
            }
            Key::Backspace => {
                typed.pop();
            }
            _ => {
                if let Some(t) = &e.text {
                    typed.extend(t.chars().filter(|c| !c.is_control()));
                }
            }
        }
    }
    text.0 = format!(
        "{}: describe the problem, Enter to save, Esc to cancel\n> {typed}_",
        reason.to_uppercase()
    );
}

type UiRoot = (With<Node>, Without<ChildOf>);

/// Takes a report's screenshot with every UI root and the outlines hidden; they come back once it's captured.
fn capture(
    path: In<PathBuf>,
    mut commands: Commands,
    mut roots: Query<(Entity, &mut Visibility), UiRoot>,
    mut gizmos: ResMut<GizmoConfigStore>,
) {
    gizmos.config_mut::<InspectGizmos>().0.enabled = false;
    let hidden: Vec<(Entity, Visibility)> = roots
        .iter_mut()
        .map(|(e, mut v)| (e, std::mem::replace(&mut *v, Visibility::Hidden)))
        .collect();
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path.0))
        .observe(
            move |_: On<ScreenshotCaptured>,
                  mut gizmos: ResMut<GizmoConfigStore>,
                  mut visibility: Query<&mut Visibility>| {
                gizmos.config_mut::<InspectGizmos>().0.enabled = true;
                for (e, v) in &hidden {
                    if let Ok(mut current) = visibility.get_mut(*e) {
                        *current = *v;
                    }
                }
            },
        );
}

/// Appends the report line to `reports.jsonl`; returns the path for its screenshot.
fn write_report(
    t: &Target,
    reason: &str,
    note: &str,
    eye: Vec3,
    ev: f32,
    sun: SunAngles,
    unlit: bool,
) -> std::io::Result<PathBuf> {
    let dir = crate::paths::reports();
    let _ = std::fs::create_dir_all(&dir);
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let line = serde_json::json!({
        "id": id.to_string(),
        "reason": reason,
        "note": note,
        "zone": t.zone,
        "lod": t.lod,
        "object": t.object,
        "material": t.material,
        "point": [t.point.x, t.point.y, t.point.z],
        "normal": [t.normal.x, t.normal.y, t.normal.z],
        "uv0": t.uv.map(|uv| [uv.x, uv.y]),
        "triangle": t.triangle,
        "ev": ev,
        "sun": format!("{},{}", sun.azimuth, sun.elevation),
        "unlit": unlit,
        "camera": format!("{},{},{},{},{},{}", eye.x, eye.y, eye.z, t.point.x, t.point.y, t.point.z),
    });
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("reports.jsonl"))?;
    writeln!(file, "{line}")?;
    Ok(dir.join(format!("{id}.png")))
}
