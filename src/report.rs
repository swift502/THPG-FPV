//! Texture bug reports. F in free camera (or `THPG_REPORT=1`, which starts there) toggles report mode; the drone
//! turns it off. Report mode is a crosshair, and a readout of the
//! surface under it, outlined (object bounds, mesh wireframe, hit triangle). Tab
//! steps to the next surface along the ray, through transparent and cut-out ones. Materials the drone flies
//! through are drawn red (C hides them).
//! 1 (texture / material) or 2 (object) then asks for a typed
//! description (Enter saves, Esc cancels) and logs that surface, appending a line
//! to `reports/reports.jsonl` and saving `reports/<id>.png` (in `paths::reports`), taken with the UI
//! and the outlines hidden. While typing, the other controls are paused (see [`crate::menu::Typing`]).
//! Report mode is only in dev builds (the `dev` feature).
//! GI is off in report mode ([`crate::gi::GiSuppressed`]), so reports and `--screenshot` match.
//!
//! Each line identifies the surface the way the converter does: zone, scene
//! object (node checksum), material key, plus the hit point, its UV, the
//! camera pose, the lighting (exposure compensation, sun direction, unlit view) and whether it was the LOD shell.
//! Reproduce a report with THPG_CAM, THPG_EV, THPG_SUN (and THPG_UNLIT) set from its fields.

use std::io::Write;

use bevy::{
    camera::primitives::Aabb,
    gizmos::config::{GizmoConfigGroup, GizmoConfigStore},
    gltf::GltfMaterialName,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings},
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk},
    shape::Aabb3d,
    text::FontSize,
};

use crate::{
    camera::ExposureCompensation,
    drone::CamMode,
    layers::{BlendLayered, BlendStandard, LayeredMaterial},
    sky::SunAngles,
    world::Unlit,
    world::{ShadowProxy, ZoneMesh, ZoneName},
};

pub fn plugin(app: &mut App) {
    app.init_resource::<ReportMode>()
        .init_gizmo_group::<ReportGizmos>()
        .add_systems(Startup, setup)
        .add_systems(OnEnter(CamMode::Drone), leave)
        .add_systems(
            Update,
            (
                (
                    pick.run_if(crate::menu::controls_active),
                    probe.run_if(crate::menu::controls_active),
                    text_entry,
                    report,
                    capture,
                    highlight,
                )
                    .chain()
                    .run_if(|m: Res<ReportMode>| m.active),
                toggle
                    .run_if(crate::menu::controls_active)
                    .run_if(in_state(CamMode::Free)),
                show_no_collision,
                suppress_gi,
            ),
        );
}

/// A mesh's own material while [show_no_collision] draws it red.
#[derive(Component)]
enum Untinted {
    Standard(Handle<StandardMaterial>),
    Layered(Handle<LayeredMaterial>),
    BlendStandard(Handle<BlendStandard>),
    BlendLayered(Handle<BlendLayered>),
}

/// In report mode, materials the drone flies through are drawn solid unlit red (unless hidden with C).
#[allow(clippy::too_many_arguments)]
fn show_no_collision(
    mut commands: Commands,
    mode: Res<ReportMode>,
    no_collision: Res<crate::drone::NoCollision>,
    mut shown: Local<bool>,
    mut red: Local<Option<Handle<StandardMaterial>>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    meshes: Query<(
        Entity,
        &GltfMaterialName,
        Option<&MeshMaterial3d<StandardMaterial>>,
        Option<&MeshMaterial3d<LayeredMaterial>>,
        Option<&MeshMaterial3d<BlendStandard>>,
        Option<&MeshMaterial3d<BlendLayered>>,
        Option<&Untinted>,
    )>,
) {
    let show = mode.active && !mode.hide_no_collision;
    if show == *shown && !no_collision.is_changed() {
        return;
    }
    *shown = show;
    let red = red
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.0, 0.0),
                unlit: true,
                ..default()
            })
        })
        .clone();
    for (entity, name, standard, layered, blend_standard, blend_layered, untinted) in &meshes {
        let wanted = show && no_collision.0.contains(&name.0);
        let mut e = commands.entity(entity);
        match (wanted, untinted) {
            (true, None) => {
                let original = if let Some(m) = blend_standard {
                    e.remove::<MeshMaterial3d<BlendStandard>>();
                    Untinted::BlendStandard(m.0.clone())
                } else if let Some(m) = blend_layered {
                    e.remove::<MeshMaterial3d<BlendLayered>>();
                    Untinted::BlendLayered(m.0.clone())
                } else if let Some(m) = layered {
                    e.remove::<MeshMaterial3d<LayeredMaterial>>();
                    Untinted::Layered(m.0.clone())
                } else if let Some(m) = standard {
                    Untinted::Standard(m.0.clone())
                } else {
                    continue;
                };
                e.insert((original, MeshMaterial3d(red.clone())));
            }
            (false, Some(original)) => {
                e.remove::<Untinted>();
                match original {
                    Untinted::Standard(h) => {
                        e.insert(MeshMaterial3d(h.clone()));
                    }
                    Untinted::Layered(h) => {
                        e.remove::<MeshMaterial3d<StandardMaterial>>()
                            .insert(MeshMaterial3d(h.clone()));
                    }
                    Untinted::BlendStandard(h) => {
                        e.remove::<MeshMaterial3d<StandardMaterial>>()
                            .insert(MeshMaterial3d(h.clone()));
                    }
                    Untinted::BlendLayered(h) => {
                        e.remove::<MeshMaterial3d<StandardMaterial>>()
                            .insert(MeshMaterial3d(h.clone()));
                    }
                }
            }
            _ => {}
        }
    }
}

/// Run condition: report mode is on.
pub fn report_active(mode: Res<ReportMode>) -> bool {
    mode.active
}

/// Outlines of the reported surface, drawn over everything.
#[derive(Default, Reflect, GizmoConfigGroup)]
struct ReportGizmos;

/// Above this many triangles, the targeted mesh is outlined by its bounds instead of its wireframe.
const WIREFRAME_MAX_TRIANGLES: usize = 20_000;

/// Report mode: F toggles it in free camera, `THPG_REPORT=1` starts in it.
#[derive(Resource)]
pub struct ReportMode {
    active: bool,
    target: Option<Target>,
    /// Which of the surfaces along the crosshair ray is targeted (Tab steps through them, front to back).
    pick: usize,
    last: String,
    /// The reason and the description being typed for it, about `target` (frozen meanwhile).
    note: Option<(&'static str, String)>,
    /// A report's screenshot to take, and whether one is being taken (UI and outlines hidden).
    capture: Option<std::path::PathBuf>,
    capturing: bool,
    /// C: hides the red no-collision highlights.
    hide_no_collision: bool,
}

/// The surface under the crosshair.
#[derive(Clone)]
struct Target {
    /// The mesh primitive hit, and the glTF node (scene object) it belongs to.
    entity: Entity,
    node: Entity,
    /// Its position among the surfaces along the ray, and their count.
    index: usize,
    hits: usize,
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

const REASONS: [(KeyCode, &str); 2] = [
    (KeyCode::Digit1, "texture/material"),
    (KeyCode::Digit2, "object"),
];

pub fn starts_active() -> bool {
    std::env::var("THPG_REPORT").is_ok_and(|v| v == "1")
}

impl ReportMode {
    /// A report note is being typed: the app's other key bindings are paused (see [`crate::menu::Typing`]).
    pub fn typing(&self) -> bool {
        self.note.is_some()
    }
}

impl Default for ReportMode {
    fn default() -> Self {
        Self {
            active: starts_active(),
            target: None,
            pick: 0,
            last: String::new(),
            note: None,
            capture: None,
            capturing: false,
            hide_no_collision: false,
        }
    }
}

#[derive(Component)]
struct ReportUi;

#[derive(Component)]
struct ReportText;

fn setup(mut commands: Commands, mode: Res<ReportMode>, mut gizmos: ResMut<GizmoConfigStore>) {
    let (config, _) = gizmos.config_mut::<ReportGizmos>();
    config.depth_bias = -1.0;
    config.line.width = 1.5;
    let visibility = if mode.active {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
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
            ui.spawn((
                Text::new("+"),
                TextFont {
                    font_size: FontSize::Px(28.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.2, 0.2)),
            ));
        });
    commands.spawn((
        ReportUi,
        ReportText,
        visibility,
        Text::default(),
        TextFont {
            font_size: FontSize::Px(15.0),
            ..default()
        },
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

/// F: report mode on / off.
fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<ReportMode>,
    ui: Query<&mut Visibility, With<ReportUi>>,
) {
    if keys.just_pressed(KeyCode::KeyF) {
        let on = !mode.active;
        set_active(&mut mode, on, ui);
    }
}

/// Report mode is for the free camera only.
fn leave(mut mode: ResMut<ReportMode>, ui: Query<&mut Visibility, With<ReportUi>>) {
    if mode.active {
        set_active(&mut mode, false, ui);
    }
}

fn set_active(mode: &mut ReportMode, on: bool, mut ui: Query<&mut Visibility, With<ReportUi>>) {
    mode.active = on;
    mode.pick = 0;
    mode.note = None;
    for mut v in &mut ui {
        *v = if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
}

/// Tab: target the next surface along the ray (through transparent and cut-out surfaces), wrapping to the front.
/// C: shows or hides the red no-collision highlights.
fn pick(keys: Res<ButtonInput<KeyCode>>, mut mode: ResMut<ReportMode>) {
    if keys.just_pressed(KeyCode::Tab) {
        mode.pick += 1;
    }
    if keys.just_pressed(KeyCode::KeyC) {
        mode.hide_no_collision = !mode.hide_no_collision;
    }
}

fn probe(
    mut mode: ResMut<ReportMode>,
    mut ray_cast: MeshRayCast,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    meshes: Query<(&ZoneMesh, Option<&GltfMaterialName>, &ChildOf), Without<ShadowProxy>>,
    parents: Query<(Option<&Name>, Option<&ChildOf>, Option<&ZoneName>)>,
    mut text: Single<&mut Text, With<ReportText>>,
    no_collision: Res<crate::drone::NoCollision>,
) {
    let (camera, transform) = *camera;
    let Some(size) = camera.logical_viewport_size() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(transform, size / 2.0) else {
        return;
    };
    let filter = |e: Entity| meshes.contains(e);
    let settings = MeshRayCastSettings::default()
        .with_filter(&filter)
        .never_early_exit();
    let hits = ray_cast.cast_ray(ray, &settings);
    if !hits.is_empty() && mode.pick >= hits.len() {
        mode.pick = 0;
    }
    let (index, count) = (mode.pick, hits.len());
    mode.target = hits.get(index).and_then(|(entity, hit)| {
        let (zone_mesh, material, child_of) = meshes.get(*entity).ok()?;
        // primitive -> glTF node (named by the object's node checksum) -> ... -> zone scene root
        let node = child_of.parent();
        let object = parents
            .get(node)
            .ok()
            .and_then(|(n, ..)| n)
            .map_or("?".into(), |n| n.to_string());
        let mut e = node;
        let zone = loop {
            let (_, up, zone) = parents.get(e).ok()?;
            if let Some(z) = zone {
                break z.0.clone();
            }
            e = up?.parent();
        };
        Some(Target {
            entity: *entity,
            node,
            index,
            hits: count,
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
            "{} {}  object {}  material {}{}  [surface {}/{}, Tab: next]\npoint {:.1} {:.1} {:.1}  distance {:.1} m",
            t.zone,
            if t.lod { "(LOD)" } else { "" },
            t.object,
            t.material,
            if no_collision.0.contains(&t.material) {
                " (no collision)"
            } else {
                ""
            },
            t.index + 1,
            t.hits,
            t.point.x,
            t.point.y,
            t.point.z,
            t.distance
        ),
        None => "nothing under the crosshair".into(),
    };
    text.0 = format!(
        "REPORT MODE  1 texture/material  2 object  3 toggle collision  C red highlights\n{target}{}",
        if mode.last.is_empty() {
            String::new()
        } else {
            format!("\n{}", mode.last)
        }
    );
}

/// Takes a report's screenshot with every UI root hidden (and no outlines, see [`highlight`]); they come
/// back once it's captured.
fn capture(
    mut mode: ResMut<ReportMode>,
    mut commands: Commands,
    mut roots: Query<(Entity, &mut Visibility), (With<Node>, Without<ChildOf>)>,
) {
    let Some(path) = mode.capture.take() else {
        return;
    };
    mode.capturing = true;
    let hidden: Vec<(Entity, Visibility)> = roots
        .iter_mut()
        .map(|(e, mut v)| (e, std::mem::replace(&mut *v, Visibility::Hidden)))
        .collect();
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path))
        .observe(
            move |_: On<ScreenshotCaptured>,
                  mut mode: ResMut<ReportMode>,
                  mut visibility: Query<&mut Visibility>| {
                mode.capturing = false;
                for (e, v) in &hidden {
                    if let Ok(mut current) = visibility.get_mut(*e) {
                        *current = *v;
                    }
                }
            },
        );
}

/// GI is off while report mode is on.
fn suppress_gi(mode: Res<ReportMode>, mut gi: ResMut<crate::gi::GiSuppressed>) {
    if gi.0 != mode.active {
        gi.0 = mode.active;
    }
}

/// Outlines the target: the object's bounds in cyan, the hit mesh (its material) as a yellow wireframe, the hit
/// triangle in red.
fn highlight(
    mode: Res<ReportMode>,
    mut gizmos: Gizmos<ReportGizmos>,
    primitives: Query<(&Mesh3d, &GlobalTransform, &Aabb)>,
    children: Query<&Children>,
    meshes: Res<Assets<Mesh>>,
) {
    if mode.capturing {
        return;
    }
    let Some(t) = &mode.target else { return };
    let corners = |aabb: &Aabb, tf: &GlobalTransform| -> [Vec3; 8] {
        let (lo, hi) = (Vec3::from(aabb.min()), Vec3::from(aabb.max()));
        std::array::from_fn(|i| {
            tf.transform_point(Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            ))
        })
    };
    // object bounds: all primitives of the glTF node, in world space
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for e in children.iter_descendants(t.node) {
        if let Ok((_, tf, aabb)) = primitives.get(e) {
            for p in corners(aabb, tf) {
                (lo, hi) = (lo.min(p), hi.max(p));
            }
        }
    }
    if lo.x <= hi.x {
        let centre = (lo + hi) / 2.0;
        gizmos.aabb_3d(
            Aabb3d::new(centre, (hi - lo) / 2.0),
            Transform::IDENTITY,
            Color::srgb(0.2, 0.9, 1.0),
        );
    }
    let Ok((mesh, tf, aabb)) = primitives.get(t.entity) else {
        return;
    };
    let Some(mesh) = meshes.get(&mesh.0) else {
        return;
    };
    let Some(positions) = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|a| a.as_float3())
    else {
        return;
    };
    let vertex = |i: usize| tf.transform_point(Vec3::from(positions[i]));
    let indices: Vec<usize> = match mesh.indices() {
        Some(idx) => idx.iter().collect(),
        None => (0..positions.len()).collect(),
    };
    let yellow = Color::srgb(1.0, 0.85, 0.1);
    if indices.len() / 3 <= WIREFRAME_MAX_TRIANGLES {
        for tri in indices.chunks_exact(3) {
            let [a, b, c] = [vertex(tri[0]), vertex(tri[1]), vertex(tri[2])];
            gizmos.linestrip([a, b, c, a], yellow);
        }
    } else {
        let (lo, hi) = corners(aabb, tf)
            .iter()
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), p| {
                (l.min(*p), h.max(*p))
            });
        gizmos.aabb_3d(
            Aabb3d::new((lo + hi) / 2.0, (hi - lo) / 2.0),
            Transform::IDENTITY,
            yellow,
        );
    }
    if let Some(tri) = t.triangle.and_then(|k| indices.get(3 * k..3 * k + 3)) {
        let [a, b, c] = [vertex(tri[0]), vertex(tri[1]), vertex(tri[2])];
        gizmos.linestrip([a, b, c, a], Color::srgb(1.0, 0.15, 0.15));
    }
}

/// Collects the report's description. Always drains the keyboard messages, so the key
/// that opened the prompt isn't typed into it.
fn text_entry(
    mut input: MessageReader<KeyboardInput>,
    mut mode: ResMut<ReportMode>,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    ev: Res<ExposureCompensation>,
    sun: Res<SunAngles>,
    unlit: Res<Unlit>,
    mut text: Single<&mut Text, With<ReportText>>,
) {
    let events: Vec<_> = input
        .read()
        .filter(|e| e.state == ButtonState::Pressed)
        .cloned()
        .collect();
    let Some((reason, mut note)) = mode.note.clone() else {
        return;
    };
    for e in events {
        match &e.logical_key {
            Key::Enter => {
                let target = mode.target.clone();
                mode.note = None;
                let mut capture = None;
                mode.last = match target {
                    Some(t) => write_report(
                        &t,
                        reason,
                        note.trim(),
                        &mut capture,
                        camera.translation(),
                        ev.0,
                        *sun,
                        unlit.0,
                    ),
                    None => "nothing to report".into(),
                };
                mode.capture = capture;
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
    text.0 = format!(
        "{}: describe the problem, Enter to save, Esc to cancel\n> {note}_",
        reason.to_uppercase()
    );
    mode.note = Some((reason, note));
}

/// 1 / 2: start typing the description of a report about the surface under the crosshair.
/// 3: toggles whether the targeted material collides with the drone.
fn report(
    keys: Res<ButtonInput<KeyCode>>,
    mut mode: ResMut<ReportMode>,
    mut no_collision: ResMut<crate::drone::NoCollision>,
) {
    if mode.note.is_some() {
        return;
    }
    if keys.just_pressed(KeyCode::Digit3) {
        mode.last = match mode.target.clone() {
            Some(t) if t.material != "?" => {
                if no_collision.toggle(&t.material) {
                    format!("material {} collides again", t.material)
                } else {
                    format!("material {}: no collision", t.material)
                }
            }
            _ => "no material under the crosshair".into(),
        };
        return;
    }
    let Some(reason) = REASONS
        .iter()
        .find(|(k, _)| keys.just_pressed(*k))
        .map(|(_, r)| *r)
    else {
        return;
    };
    if mode.target.is_none() {
        mode.last = "nothing to report".into();
        return;
    }
    mode.note = Some((reason, String::new()));
}

/// Appends the report line and asks for the screenshot; returns the status message.
#[allow(clippy::too_many_arguments)]
fn write_report(
    t: &Target,
    reason: &str,
    note: &str,
    capture: &mut Option<std::path::PathBuf>,
    eye: Vec3,
    ev: f32,
    sun: SunAngles,
    unlit: bool,
) -> String {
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
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("reports.jsonl"))
        .and_then(|mut f| writeln!(f, "{line}"));
    match written {
        Ok(()) => {
            *capture = Some(dir.join(format!("{id}.png")));
            if note.is_empty() {
                format!("reported {} {}: {reason}", t.zone, t.material)
            } else {
                format!("reported {} {}: {reason}: {note}", t.zone, t.material)
            }
        }
        Err(e) => format!("report failed: {e}"),
    }
}
