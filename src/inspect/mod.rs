//! Surface inspection in free camera (dev builds only, the `dev` feature): a crosshair, and a readout of the surface
//! under it, outlined (object bounds, mesh wireframe, hit triangle). Tab steps to the next surface along the ray,
//! through transparent and cut-out ones. F opens the debug menu (see [`menu`]), which lists the modes, and closes the
//! active one; report, tagging and zone mode also have keys, which toggle them. The drone and spawn selection turn inspection off.
//! - reports of surfaces and views (R, or `THPG_REPORT=1`, which starts there), see [`report`];
//! - tagging mode (T): material tags (no collision, wires, emissive, no GI occlusion, no sway), see [`tagging`];
//! - rebuilt normals: meshes with normals rebuilt from geometry are purple;
//! - portal editor: create and edit upright portal pairs, see [`portals`];
//! - light editor: lamps for the baked lighting, see [`lights`];
//! - zone mode (Z): which zones draw from where, in its own panel, see [`zones`];
//! - sound box editor: boxes with their own ambient loop, see [`sounds`];
//! - water sound editor: points where water is heard, see [`water`];
//! - spawn editor: each segment's spawn point and view, see [`spawns`].

mod lights;
mod menu;
mod portals;
mod report;
mod select;
mod sounds;
mod spawns;
mod tagging;
mod water;
mod zones;

use bevy::{
    camera::primitives::Aabb,
    gizmos::config::{GizmoConfigGroup, GizmoConfigStore},
    gltf::GltfMaterialName,
    picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings, RayCastVisibility},
    prelude::*,
    shape::Aabb3d,
    text::FontSize,
};

use crate::{
    fpv::drone::CamMode,
    render::gi::{GiSuppressed, LightsHeld},
    world::{
        self, ShadowProxy, ZoneMesh, ZoneName, ambience::SoundBoxes, lights::Lights,
        portals::Portals, spawns::Spawns, water_sounds::WaterSounds,
    },
};

pub use menu::DebugMenu;
pub use report::Note;
pub use water::RadiusEntry;

pub fn plugin(app: &mut App) {
    app.init_resource::<Inspect>()
        .init_resource::<zones::Picked>()
        .init_resource::<RadiusEntry>()
        .init_gizmo_group::<InspectGizmos>()
        .add_systems(Startup, (setup, zones::spawn_panel))
        .add_systems(OnEnter(CamMode::Drone), turn_off)
        .add_systems(OnEnter(CamMode::Spawn), turn_off)
        .add_systems(
            PreUpdate,
            (
                toggle,
                portals::select.run_if(in_mode(Mode::Portals)),
                lights::select.run_if(in_mode(Mode::Lights)),
            )
                .chain()
                .after(crate::fpv::forward_input)
                .run_if(crate::ui::menu::controls_active)
                .run_if(in_state(CamMode::Free)),
        )
        .add_systems(
            Update,
            (
                show_ui,
                portals::edit
                    .run_if(crate::ui::menu::controls_active)
                    .run_if(in_mode(Mode::Portals)),
                portals::draw.after(portals::edit),
                lights::edit
                    .run_if(crate::ui::menu::controls_active)
                    .run_if(in_mode(Mode::Lights)),
                lights::draw.after(lights::edit),
                sounds::edit
                    .run_if(crate::ui::menu::controls_active)
                    .run_if(in_mode(Mode::Sounds)),
                sounds::draw.after(sounds::edit),
                water::text_entry,
                water::edit
                    .after(water::text_entry)
                    .run_if(crate::ui::menu::controls_active.or_else(water_typing))
                    .run_if(in_mode(Mode::Water)),
                water::draw.after(water::edit),
                spawns::edit
                    .run_if(crate::ui::menu::controls_active)
                    .run_if(in_mode(Mode::Spawns)),
                spawns::draw
                    .after(spawns::edit)
                    .run_if(in_mode(Mode::Spawns)),
                (pick, probe)
                    .chain()
                    .in_set(Probe)
                    .run_if(crate::ui::menu::controls_active)
                    .run_if(inspects_surface),
                highlight.after(report::text_entry).run_if(inspects_surface),
                gi_holds,
            ),
        )
        .add_systems(
            PostUpdate,
            (
                zones::edit
                    .run_if(crate::ui::menu::controls_active)
                    .run_if(in_mode(Mode::Zones)),
                zones::show_panel,
            )
                .chain()
                .after(world::zones::locate)
                .before(world::zones::apply),
        )
        .add_systems(
            Last,
            (
                select::save_edits(Portals::save),
                select::save_edits(Lights::save),
                select::save_edits(SoundBoxes::save),
                select::save_edits(WaterSounds::save),
                select::save_edits(Spawns::save),
            )
                .before(crate::fpv::terminate),
        )
        .add_plugins((menu::plugin, report::plugin, tagging::plugin));
}

/// `THPG_REPORT=1`: start in report mode (and so in free camera).
pub fn starts_in_report() -> bool {
    crate::env::flag("THPG_REPORT")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Report,
    Tagging,
    Normals,
    Portals,
    Lights,
    Zones,
    Sounds,
    Water,
    Spawns,
}

impl Mode {
    const ALL: [Mode; 9] = [
        Mode::Report,
        Mode::Tagging,
        Mode::Normals,
        Mode::Portals,
        Mode::Lights,
        Mode::Zones,
        Mode::Sounds,
        Mode::Water,
        Mode::Spawns,
    ];

    fn key(self) -> Option<KeyCode> {
        match self {
            Mode::Report => Some(KeyCode::KeyR),
            Mode::Tagging => Some(KeyCode::KeyT),
            Mode::Zones => Some(KeyCode::KeyZ),
            _ => None,
        }
    }

    fn key_name(self) -> Option<&'static str> {
        match self {
            Mode::Report => Some("R"),
            Mode::Tagging => Some("T"),
            Mode::Zones => Some("Z"),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Mode::Report => "Report mode",
            Mode::Tagging => "Tagging mode",
            Mode::Normals => "Rebuilt normals",
            Mode::Portals => "Portal editor",
            Mode::Lights => "Light editor",
            Mode::Zones => "Zone mode",
            Mode::Sounds => "Sound boxes",
            Mode::Water => "Water sounds",
            Mode::Spawns => "Spawn points",
        }
    }

    /// The readout's first line.
    fn header(self) -> &'static str {
        match self {
            Mode::Report => {
                "REPORT MODE  1 texture/material  2 object  3 view  4 GI on/off  R / F close"
            }
            Mode::Tagging => {
                "TAGGING MODE  1 toggle collision  2 toggle wire  3 emissive high/low/off  4 toggle GI occlusion  5 toggle sway  T / F close"
            }
            Mode::Normals => "REBUILT NORMALS  purple: rebuilt meshes  F close",
            Mode::Portals => {
                "PORTALS   Tab Select   1 Move   2 Yaw   3 Resize pair   4 Create   5 One-way   6 Delete pair   F Close"
            }
            Mode::Lights => {
                "LIGHTS   1 Point   2 Spot   3 Move   4 Flip spot   5 Delete   Tab Select   F Close"
            }
            // its panel has its own
            Mode::Zones => "",
            Mode::Sounds => {
                "SOUND BOXES   1 Draw box (corner, corner)   2 Assign sound   3 Delete box   Tab Select   F Close"
            }
            Mode::Water => {
                "WATER SOUNDS   1 Place   2 Assign sound   3 Delete   4 Radius   Tab Select   F Close"
            }
            Mode::Spawns => {
                "SPAWNS   1 Place spawn point   2 Set view to camera   3 Remove from zone   F Close"
            }
        }
    }

    fn readout(self, target: &str, status: &str) -> String {
        let mut text = self.header().to_owned();
        for line in [target, status] {
            if !line.is_empty() {
                text.push('\n');
                text.push_str(line);
            }
        }
        text
    }
}

fn inspects_surface(inspect: Res<Inspect>) -> bool {
    matches!(
        inspect.mode,
        Some(Mode::Report | Mode::Tagging | Mode::Normals)
    )
}

/// Run condition: a radius is being typed, so the water editor keeps its readout up to date.
fn water_typing(entry: Res<RadiusEntry>) -> bool {
    entry.typing()
}

/// Run condition: the mode is on.
fn in_mode(mode: Mode) -> impl Fn(Res<Inspect>) -> bool {
    move |i: Res<Inspect>| i.mode == Some(mode)
}

/// The inspection state, shared by the modes.
#[derive(Resource)]
pub struct Inspect {
    mode: Option<Mode>,
    editor: portals::Editor,
    lights: lights::Editor,
    sounds: sounds::Editor,
    water: water::Editor,
    /// Report mode's 4: the lightmap is hidden until the mode closes.
    hide_gi: bool,
    target: Option<Target>,
    /// Which of the surfaces along the crosshair ray is targeted (Tab steps through them, front to back).
    pick: usize,
    /// The last action's outcome, shown under the readout.
    status: String,
}

impl Default for Inspect {
    fn default() -> Self {
        Self {
            mode: starts_in_report().then_some(Mode::Report),
            editor: default(),
            lights: default(),
            sounds: default(),
            water: default(),
            hide_gi: false,
            target: None,
            pick: 0,
            status: String::new(),
        }
    }
}

impl Inspect {
    /// An editor has the movement keys.
    pub fn moving_something(&self) -> bool {
        self.editor.active() || self.lights.moving()
    }

    fn set_mode(&mut self, mode: Option<Mode>) {
        if self.mode != mode {
            *self = Self {
                mode,
                ..Self::default()
            };
        }
    }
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

/// Where the target and readout are updated; the modes' systems run after it.
#[derive(SystemSet, Clone, PartialEq, Eq, Hash, Debug)]
struct Probe;

/// Outlines of the target, drawn over everything.
#[derive(Default, Reflect, GizmoConfigGroup)]
struct InspectGizmos;

/// Above this many triangles, the targeted mesh is outlined by its bounds instead of its wireframe.
const WIREFRAME_MAX_TRIANGLES: usize = 20_000;

/// The crosshair and the readout.
#[derive(Component)]
struct InspectUi;

#[derive(Component)]
struct Readout;

fn setup(
    mut commands: Commands,
    mut gizmos: ResMut<GizmoConfigStore>,
    mut inspect: ResMut<Inspect>,
    screenshot: Option<Res<crate::screenshot::ScreenshotRequest>>,
) {
    // THPG_REPORT must not add outlines or suppress an explicit screenshot bake.
    if screenshot.is_some() {
        inspect.set_mode(None);
    }
    let (config, _) = gizmos.config_mut::<InspectGizmos>();
    config.depth_bias = -1.0;
    config.line.width = 1.5;
    commands
        .spawn((
            InspectUi,
            Visibility::Hidden,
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
        InspectUi,
        Readout,
        Visibility::Hidden,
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

/// F closes the active mode, or with none opens or closes the debug menu. A mode's key turns it on, or off when it's the current one.
fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut inspect: ResMut<Inspect>,
    mut menu: ResMut<DebugMenu>,
) {
    if keys.just_pressed(KeyCode::KeyF) {
        if inspect.mode.is_some() {
            inspect.set_mode(None);
        } else {
            menu.0 ^= true;
        }
    } else if let Some(mode) = Mode::ALL
        .into_iter()
        .find(|m| m.key().is_some_and(|k| keys.just_pressed(k)))
    {
        let next = (inspect.mode != Some(mode)).then_some(mode);
        inspect.set_mode(next);
        menu.0 = false;
    }
}

/// Leaving the free camera.
fn turn_off(mut inspect: ResMut<Inspect>, mut menu: ResMut<DebugMenu>) {
    inspect.set_mode(None);
    menu.set_if_neq(DebugMenu(false));
}

/// Zone mode has its own panel.
fn show_ui(inspect: Res<Inspect>, mut ui: Query<&mut Visibility, With<InspectUi>>) {
    for mut v in &mut ui {
        let show = !matches!(inspect.mode, None | Some(Mode::Zones));
        v.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

/// Tab: target the next surface along the ray (through transparent and cut-out surfaces), wrapping to the front.
fn pick(keys: Res<ButtonInput<KeyCode>>, mut inspect: ResMut<Inspect>) {
    if keys.just_pressed(KeyCode::Tab) {
        inspect.pick += 1;
    }
}

/// Finds the target and writes the readout.
fn probe(
    mut inspect: ResMut<Inspect>,
    mut ray_cast: MeshRayCast,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    meshes: Query<(&ZoneMesh, Option<&GltfMaterialName>, &ChildOf), Without<ShadowProxy>>,
    parents: Query<(Option<&Name>, Option<&ChildOf>, Option<&ZoneName>)>,
    mut text: Single<&mut Text, With<Readout>>,
    tags: tagging::MaterialTags,
) {
    let Some(mode) = inspect.mode else { return };
    let (camera, transform) = *camera;
    let Some(size) = camera.logical_viewport_size() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(transform, size / 2.0) else {
        return;
    };
    let filter = |e: Entity| meshes.contains(e);
    let settings = MeshRayCastSettings::default()
        // Hidden zones stay extracted for pipeline warmup. Pick only shown geometry.
        .with_visibility(RayCastVisibility::Visible)
        .with_filter(&filter)
        .never_early_exit();
    let hits = ray_cast.cast_ray(ray, &settings);
    if !hits.is_empty() && inspect.pick >= hits.len() {
        inspect.pick = 0;
    }
    let (index, count) = (inspect.pick, hits.len());
    inspect.target = hits.get(index).and_then(|(entity, hit)| {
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
    let target = match &inspect.target {
        Some(t) => format!(
            "{} {}  object {}  material {}{}  [surface {}/{}, Tab: next]\npoint {:.1} {:.1} {:.1}  distance {:.1} m",
            t.zone,
            if t.lod { "(LOD)" } else { "" },
            t.object,
            t.material,
            if mode == Mode::Tagging {
                tags.names(&t.material)
            } else {
                String::new()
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
    let gi = if inspect.hide_gi { "\nGI hidden" } else { "" };
    text.0 = mode.readout(&format!("{target}{gi}"), &inspect.status);
}

/// Report mode can hide the lightmap, and lamps are baked once their editor closes.
fn gi_holds(
    inspect: Res<Inspect>,
    mut hidden: ResMut<GiSuppressed>,
    mut lights: ResMut<LightsHeld>,
) {
    hidden.set_if_neq(GiSuppressed(inspect.hide_gi));
    lights.set_if_neq(LightsHeld(inspect.mode == Some(Mode::Lights)));
}

/// Outlines the target: the object's bounds in cyan, the hit mesh (its material) as a yellow wireframe, the hit
/// triangle in red.
fn highlight(
    inspect: Res<Inspect>,
    mut gizmos: Gizmos<InspectGizmos>,
    primitives: Query<(&Mesh3d, &GlobalTransform, &Aabb)>,
    children: Query<&Children>,
    meshes: Res<Assets<Mesh>>,
    shot: Res<report::PendingShot>,
) {
    let Some(t) = inspect.target.as_ref().filter(|_| !shot.taking()) else {
        return;
    };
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
        for &tri in indices.as_chunks().0 {
            let [a, b, c] = tri.map(vertex);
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
