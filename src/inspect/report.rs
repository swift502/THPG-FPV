//! X reports a surface (1 texture/material, 2 object). F reports the view (1) with the current GI setting.
//! Both ask for a typed description (Enter saves, Esc cancels), appending a line to `reports/reports.jsonl` and
//! saving `reports/<id>.png` (in `paths::reports`), taken with the UI and the outlines hidden. While typing, the other
//! controls are paused (see [`crate::ui::menu::Typing`]).
//!
//! Both record camera pose and lighting. X includes the zone, object, material, hit point, UV and LOD.
//! Reproduce with THPG_CAM, THPG_EV, THPG_SUN and THPG_UNLIT. Pass F's optional `lighting_cache`
//! to `--screenshot out.png --gi <file>` for the archived bake.

use std::{io::Write, path::PathBuf};

use bevy::{
    camera::visibility::VisibilitySystems,
    gizmos::config::GizmoConfigStore,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk},
};

use super::{Inspect, InspectGizmos, Mode, Probe, Readout, Target};
use crate::{
    render::{
        camera::ExposureCompensation,
        gi::{Baker, GiSettings},
        sky::SunAngles,
    },
    world::Unlit,
};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Note>()
        .init_resource::<PendingShot>()
        .add_systems(
            Update,
            (
                text_entry,
                start.run_if(crate::ui::menu::controls_active),
                readout,
            )
                .chain()
                .after(Probe)
                .run_if(|i: Res<Inspect>| matches!(i.mode, Some(Mode::Report | Mode::ViewReport))),
        )
        .add_systems(
            PostUpdate,
            capture.before(VisibilitySystems::VisibilityPropagate),
        );
}

/// The reason and the description being typed. The camera stays still meanwhile.
#[derive(Resource, Default)]
pub struct Note(Option<(&'static str, String)>);

impl Note {
    /// A report note is being typed: the app's other key bindings are paused (see [`crate::ui::menu::Typing`]).
    pub fn typing(&self) -> bool {
        self.0.is_some()
    }
}

/// Only X requires a hit under the crosshair.
fn start(keys: Res<ButtonInput<KeyCode>>, mut inspect: ResMut<Inspect>, mut note: ResMut<Note>) {
    let reason = match inspect.mode {
        Some(Mode::ViewReport) if keys.just_pressed(KeyCode::Digit1) => "view",
        Some(Mode::Report) if keys.just_pressed(KeyCode::Digit1) => "texture/material",
        Some(Mode::Report) if keys.just_pressed(KeyCode::Digit2) => "object",
        _ => return,
    };
    if inspect.mode == Some(Mode::Report) && inspect.target.is_none() {
        inspect.status = "nothing to report".into();
        return;
    }
    inspect.status.clear();
    note.0 = Some((reason, String::new()));
}

/// Collects the report's description. Always drains the keyboard messages, so the key
/// that opened the prompt isn't typed into it.
#[allow(clippy::too_many_arguments)]
fn text_entry(
    mut shot: ResMut<PendingShot>,
    mut input: MessageReader<KeyboardInput>,
    mut inspect: ResMut<Inspect>,
    mut note: ResMut<Note>,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    ev: Res<ExposureCompensation>,
    sun: Res<SunAngles>,
    unlit: Res<Unlit>,
    gi: Res<GiSettings>,
    mut baker: ResMut<Baker>,
) {
    let Some((reason, typed)) = &mut note.0 else {
        input.clear();
        return;
    };
    let reason = *reason;
    for e in input.read().filter(|e| e.state == ButtonState::Pressed) {
        match &e.logical_key {
            Key::Enter => {
                let typed = std::mem::take(typed);
                note.0 = None;
                let typed = typed.trim();
                let target = inspect.target.as_ref();
                let mut line = report_line(
                    target, reason, typed, &camera, ev.0, *sun, unlit.0, gi.enabled,
                );
                if inspect.mode == Some(Mode::ViewReport) && gi.enabled {
                    match baker.archive(&gi) {
                        Ok(Some(path)) => {
                            line["lighting_cache"] = path.into();
                        }
                        Ok(None) => info!("View report has no finished GI bake"),
                        Err(e) => warn!("Couldn't archive report lighting: {e}"),
                    }
                }
                let missing_bake = gi.enabled && line.get("lighting_cache").is_none();
                inspect.status = match write_report(line) {
                    Ok(screenshot) => {
                        shot.0 = Some(screenshot);
                        let mut status = match target {
                            None if missing_bake => "reported view without GI cache".into(),
                            None => "reported view".into(),
                            Some(t) => format!("reported {} {}: {reason}", t.zone, t.material),
                        };
                        if !typed.is_empty() {
                            status += &format!(": {typed}");
                        }
                        status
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
}

/// The prompt replaces the normal readout while typing. X gets its idle text from probe.
fn readout(inspect: Res<Inspect>, note: Res<Note>, mut text: Single<&mut Text, With<Readout>>) {
    if let Some((reason, typed)) = &note.0 {
        text.0 = format!(
            "{}: describe the problem, Enter to save, Esc to cancel\n> {typed}_",
            reason.to_uppercase()
        );
    } else if inspect.mode == Some(Mode::ViewReport) && inspect.is_changed() {
        text.0 = Mode::ViewReport.readout("", &inspect.status);
    }
}

type UiRoot = (With<Node>, Without<ChildOf>);

#[derive(Resource, Default)]
struct PendingShot(Option<PathBuf>);

/// Hide UI after Update so the GI progress bar and prompt can't reappear in the shot.
fn capture(
    mut shot: ResMut<PendingShot>,
    mut commands: Commands,
    mut roots: Query<(Entity, &mut Visibility), UiRoot>,
    mut gizmos: ResMut<GizmoConfigStore>,
) {
    let Some(path) = shot.0.take() else { return };
    gizmos.config_mut::<InspectGizmos>().0.enabled = false;
    let hidden: Vec<(Entity, Visibility)> = roots
        .iter_mut()
        .map(|(e, mut v)| (e, std::mem::replace(&mut *v, Visibility::Hidden)))
        .collect();
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path))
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

/// A view report can look into empty space. Use a point ahead for THPG_CAM.
#[allow(clippy::too_many_arguments)]
fn report_line(
    target: Option<&Target>,
    reason: &str,
    note: &str,
    camera: &GlobalTransform,
    ev: f32,
    sun: SunAngles,
    unlit: bool,
    gi: bool,
) -> serde_json::Value {
    let eye = camera.translation();
    let look = target.map_or_else(|| eye + camera.forward() * 100.0, |t| t.point);
    let mut line = serde_json::json!({
        "reason": reason,
        "note": note,
        "ev": ev,
        "sun": format!("{},{}", sun.azimuth, sun.elevation),
        "unlit": unlit,
        "camera": format!("{},{},{},{},{},{}", eye.x, eye.y, eye.z, look.x, look.y, look.z),
    });
    if let Some(t) = target {
        line["zone"] = serde_json::json!(t.zone);
        line["lod"] = serde_json::json!(t.lod);
        line["object"] = serde_json::json!(t.object);
        line["material"] = serde_json::json!(t.material);
        line["point"] = serde_json::json!(t.point.to_array());
        line["normal"] = serde_json::json!(t.normal.to_array());
        line["uv0"] = serde_json::json!(t.uv.map(|uv| uv.to_array()));
        line["triangle"] = serde_json::json!(t.triangle);
    } else {
        line["gi"] = gi.into();
    }
    line
}

/// Appends the report line to `reports.jsonl` and returns the path for its screenshot.
fn write_report(mut line: serde_json::Value) -> std::io::Result<PathBuf> {
    let dir = crate::paths::reports();
    std::fs::create_dir_all(&dir)?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    line["id"] = id.to_string().into();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("reports.jsonl"))?;
    writeln!(file, "{line}")?;
    Ok(dir.join(format!("{id}.png")))
}
