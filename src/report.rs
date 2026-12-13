//! Texture bug reports. F toggles report mode: a crosshair, and a readout of the
//! surface under it. 1 (texture / material) or 2 (object) then asks for a typed
//! description (Enter saves, Esc cancels) and logs that surface, appending a line
//! to `reports/reports.jsonl` and saving `reports/<id>.png`. While typing, the
//! other controls are paused (see [`not_typing`]).
//!
//! Each line identifies the surface the way the converter does: zone, scene
//! object (node checksum), material key, plus the hit point, its UV, the
//! camera pose, the exposure compensation (EV) and whether it was the LOD shell.

use std::io::Write;

use bevy::{
    camera_controller::free_camera::FreeCameraState,
    gltf::GltfMaterialName,
    input::{keyboard::{Key, KeyboardInput}, ButtonState},
    picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings},
    prelude::*,
    text::FontSize,
    render::view::screenshot::{save_to_disk, Screenshot},
};

use crate::{camera::ExposureCompensation, world::{ZoneMesh, ZoneName, ASSETS_DIR}};

pub fn plugin(app: &mut App) {
    app.init_resource::<ReportMode>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                toggle.run_if(not_typing),
                (probe.run_if(not_typing), text_entry, report).chain().run_if(|m: Res<ReportMode>| m.active),
                pause_camera.run_if(resource_changed::<ReportMode>),
            ),
        );
}

/// Run condition for the app's other key bindings: false while a report note is being typed.
pub fn not_typing(mode: Res<ReportMode>) -> bool {
    mode.note.is_none()
}

const REASONS: [(KeyCode, &str); 2] = [(KeyCode::Digit1, "texture/material"), (KeyCode::Digit2, "object")];

/// `THPG_REPORT=1` starts in report mode.
#[derive(Resource)]
pub struct ReportMode {
    active: bool,
    target: Option<Target>,
    last: String,
    /// The reason and the description being typed for it, about `target` (frozen meanwhile).
    note: Option<(&'static str, String)>,
}

/// The surface under the crosshair.
#[derive(Clone)]
struct Target {
    zone: String,
    lod: bool,
    object: String,
    material: String,
    point: Vec3,
    normal: Vec3,
    uv: Option<Vec2>,
    triangle: Option<usize>,
    distance: f32,
}

impl Default for ReportMode {
    fn default() -> Self {
        Self {
            active: std::env::var("THPG_REPORT").is_ok_and(|v| v == "1"),
            target: None,
            last: String::new(),
            note: None,
        }
    }
}

#[derive(Component)]
struct ReportUi;

#[derive(Component)]
struct ReportText;

fn setup(mut commands: Commands, mode: Res<ReportMode>) {
    let visibility = if mode.active { Visibility::Inherited } else { Visibility::Hidden };
    commands
        .spawn((
            ReportUi,
            visibility,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|ui| {
            ui.spawn((Text::new("+"), TextFont { font_size: FontSize::Px(28.0), ..default() }, TextColor(Color::srgb(1.0, 0.2, 0.2))));
        });
    commands.spawn((
        ReportUi,
        ReportText,
        visibility,
        Text::default(),
        TextFont { font_size: FontSize::Px(15.0), ..default() },
        TextColor(Color::srgb(1.0, 1.0, 0.6)),
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
        Node {
            position_type: PositionType::Absolute,
            top: px(10.0),
            left: px(10.0),
            padding: UiRect::all(px(6.0)),
            ..default()
        },
    ));
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<ReportMode>,
    mut ui: Query<&mut Visibility, With<ReportUi>>,
) {
    if keys.just_pressed(KeyCode::KeyF) {
        mode.active = !mode.active;
        for mut v in &mut ui {
            *v = if mode.active { Visibility::Inherited } else { Visibility::Hidden };
        }
    }
}

fn probe(
    mut mode: ResMut<ReportMode>,
    mut ray_cast: MeshRayCast,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    meshes: Query<(&ZoneMesh, Option<&GltfMaterialName>, &ChildOf)>,
    parents: Query<(Option<&Name>, Option<&ChildOf>, Option<&ZoneName>)>,
    mut text: Single<&mut Text, With<ReportText>>,
) {
    let (camera, transform) = *camera;
    let Some(size) = camera.logical_viewport_size() else { return };
    let Ok(ray) = camera.viewport_to_world(transform, size / 2.0) else { return };
    let filter = |e: Entity| meshes.contains(e);
    let settings = MeshRayCastSettings::default().with_filter(&filter);
    mode.target = ray_cast.cast_ray(ray, &settings).first().and_then(|(entity, hit)| {
        let (zone_mesh, material, child_of) = meshes.get(*entity).ok()?;
        // primitive -> glTF node (named by the object's node checksum) -> ... -> zone scene root
        let object = parents.get(child_of.parent()).ok().and_then(|(n, ..)| n).map_or("?".into(), |n| n.to_string());
        let mut e = child_of.parent();
        let zone = loop {
            let (_, up, zone) = parents.get(e).ok()?;
            if let Some(z) = zone {
                break z.0.clone();
            }
            e = up?.parent();
        };
        Some(Target {
            zone,
            lod: zone_mesh.lod,
            object,
            material: material.map_or("?".into(), |m| m.0.clone()),
            point: hit.point,
            normal: hit.normal.normalize_or_zero(),
            uv: hit.uv,
            triangle: hit.triangle_index,
            distance: hit.distance,
        })
    });
    let target = match &mode.target {
        Some(t) => format!(
            "{} {}  object {}  material {}\npoint {:.1} {:.1} {:.1}  distance {:.1} m",
            t.zone,
            if t.lod { "(LOD)" } else { "" },
            t.object,
            t.material,
            t.point.x,
            t.point.y,
            t.point.z,
            t.distance
        ),
        None => "nothing under the crosshair".into(),
    };
    text.0 = format!(
        "REPORT MODE [F]  1 texture/material  2 object\n{target}{}",
        if mode.last.is_empty() { String::new() } else { format!("\n{}", mode.last) }
    );
}

fn pause_camera(mode: Res<ReportMode>, mut cameras: Query<&mut FreeCameraState>) {
    for mut camera in &mut cameras {
        camera.enabled = mode.note.is_none();
    }
}

/// Collects the report's description. Always drains the keyboard messages, so the key
/// that opened the prompt isn't typed into it.
fn text_entry(
    mut input: MessageReader<KeyboardInput>,
    mut mode: ResMut<ReportMode>,
    mut commands: Commands,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    ev: Res<ExposureCompensation>,
    mut text: Single<&mut Text, With<ReportText>>,
) {
    let events: Vec<_> = input.read().filter(|e| e.state == ButtonState::Pressed).cloned().collect();
    let Some((reason, mut note)) = mode.note.clone() else { return };
    for e in events {
        match &e.logical_key {
            Key::Enter => {
                let target = mode.target.clone();
                mode.note = None;
                mode.last = match target {
                    Some(t) => write_report(&t, reason, note.trim(), &mut commands, camera.translation(), ev.0),
                    None => "nothing to report".into(),
                };
                return;
            }
            Key::Escape => {
                mode.note = None;
                mode.last = "report cancelled".into();
                return;
            }
            Key::Backspace => {
                note.pop();
            }
            _ => {
                if let Some(t) = &e.text {
                    note.extend(t.chars().filter(|c| !c.is_control()));
                }
            }
        }
    }
    text.0 = format!("{}: describe the problem, Enter to save, Esc to cancel\n> {note}_", reason.to_uppercase());
    mode.note = Some((reason, note));
}

/// 1 / 2: start typing the description of a report about the surface under the crosshair.
fn report(keys: Res<ButtonInput<KeyCode>>, mut mode: ResMut<ReportMode>) {
    if mode.note.is_some() {
        return;
    }
    let Some(reason) = REASONS.iter().find(|(k, _)| keys.just_pressed(*k)).map(|(_, r)| *r) else { return };
    if mode.target.is_none() {
        mode.last = "nothing to report".into();
        return;
    }
    mode.note = Some((reason, String::new()));
}

/// Appends the report line and saves the screenshot; returns the status message.
fn write_report(t: &Target, reason: &str, note: &str, commands: &mut Commands, eye: Vec3, ev: f32) -> String {
    let dir = std::path::Path::new(ASSETS_DIR).parent().unwrap().join("reports");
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
        "camera": format!("{},{},{},{},{},{}", eye.x, eye.y, eye.z, t.point.x, t.point.y, t.point.z),
    });
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("reports.jsonl"))
        .and_then(|mut f| writeln!(f, "{line}"));
    match written {
        Ok(()) => {
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(dir.join(format!("{id}.png"))));
            if note.is_empty() {
                format!("reported {} {}: {reason}", t.zone, t.material)
            } else {
                format!("reported {} {}: {reason}: {note}", t.zone, t.material)
            }
        }
        Err(e) => format!("report failed: {e}"),
    }
}
