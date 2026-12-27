//! Spawn selection, where the app starts: the camera shows a segment from its view point, with arrows to the other
//! segments that have spawn data (`data/spawns.json`) and a mark for each, which the Left and Right keys also step through, and a Spawn button (or Enter), which flies the drone from it. Without any
//! spawn data it logs an error and leaves for the free camera at the origin. The segment shown is saved to `config.ini`
//! and shown again at the next launch.

use bevy::{
    camera_controller::free_camera::FreeCameraState,
    input::InputSystems,
    input_focus::{InputFocus, InputFocusSystems},
    prelude::*,
    text::FontWeight,
    ui_widgets::Activate,
};

use crate::{
    fpv::drone::{CamMode, Launch},
    screenshot::ScreenshotRequest,
    ui::{
        ACCENT, HUD, LINE, LINE_STRONG, MILK, Skin, UiFonts, button, caption, eyebrow, icon,
        keycap, label, shadow, text,
    },
    world::spawns::Spawns,
};

pub fn plugin(app: &mut App) {
    app.init_resource::<Selected>()
        .add_systems(OnEnter(CamMode::Spawn), enter)
        // no button keeps the focus, or Enter would press it too
        .add_systems(
            PreUpdate,
            unfocus
                .after(InputSystems)
                .before(InputFocusSystems::Dispatch)
                .run_if(in_state(CamMode::Spawn))
                .run_if(crate::ui::menu::controls_active),
        )
        .add_systems(OnExit(CamMode::Spawn), unfocus)
        .add_systems(
            Update,
            (keys.run_if(crate::ui::menu::controls_active), show)
                .chain()
                .run_if(in_state(CamMode::Spawn)),
        )
        .add_systems(
            Update,
            save.run_if(resource_changed::<Selected>)
                .run_if(not(resource_exists::<ScreenshotRequest>)),
        )
        .add_observer(on_activate);
}

/// Where `config.ini` keeps the segment last shown: section and key.
const CONFIG: (&str, &str) = ("spawn", "selected");

/// The segment shown, kept between visits and launches.
#[derive(Resource, Default)]
struct Selected(String);

#[derive(Component, Clone, Copy)]
enum Choice {
    Previous,
    Next,
    Spawn,
}

#[derive(Component)]
struct ZoneLabel;

/// The row of marks, one per segment.
#[derive(Component)]
struct Pips;

/// The camera gets the free camera's lens, and the bar along the bottom appears.
fn enter(
    mut commands: Commands,
    f: Res<UiFonts>,
    spawns: Res<Spawns>,
    screenshot: Option<Res<ScreenshotRequest>>,
    mut selected: ResMut<Selected>,
    camera: Single<(&mut Transform, &mut FreeCameraState, &mut Projection), With<Camera3d>>,
    mut mode: ResMut<NextState<CamMode>>,
) {
    let (mut transform, mut free, mut projection) = camera.into_inner();
    free.enabled = false;
    if let Projection::Perspective(p) = &mut *projection {
        let default = PerspectiveProjection::default();
        p.fov = default.fov;
        p.near = default.near;
    }
    let Some(first) = spawns.zones().next() else {
        error!("no spawn data in spawns.json");
        *transform = Transform::IDENTITY;
        mode.set(CamMode::Free);
        return;
    };
    if !spawns.zones().any(|z| z == selected.0) {
        // screenshot runs skip config.ini, as for the menu's settings
        let saved = screenshot
            .is_none()
            .then(|| crate::config::get(CONFIG.0, CONFIG.1))
            .flatten();
        let last = spawns.zones().find(|z| Some(*z) == saved.as_deref());
        selected.0 = last.unwrap_or(first).to_owned();
    }
    // places the camera and writes the name
    selected.set_changed();

    commands
        .spawn((
            DespawnOnExit(CamMode::Spawn),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                bottom: px(32.0),
                width: percent(100.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: px(420.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Stretch,
                    row_gap: px(14.0),
                    padding: UiRect::axes(px(18.0), px(16.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    ..default()
                },
                BackgroundColor(HUD),
                BorderColor::all(LINE),
                shadow(8.0, 32.0),
            ))
            .with_children(|panel| {
                panel.spawn((
                    Node {
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    children![eyebrow(&f, "Select spawn point")],
                ));
                panel
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(12.0),
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn(arrow(&f, Choice::Previous, icon::CHEVRON_LEFT));
                        row.spawn(Node {
                            flex_grow: 1.0,
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: px(8.0),
                            ..default()
                        })
                        .with_children(|middle| {
                            middle.spawn((
                                ZoneLabel,
                                label(&f, "", 26.0, MILK, FontWeight::SEMIBOLD, 0.12),
                            ));
                            middle.spawn((
                                Pips,
                                Node {
                                    column_gap: px(4.0),
                                    ..default()
                                },
                            ));
                        });
                        row.spawn(arrow(&f, Choice::Next, icon::CHEVRON_RIGHT));
                    });
                let skin = Skin::PRIMARY;
                panel
                    .spawn((Choice::Spawn, button(skin, 48.0, 16.0)))
                    .with_children(|b| {
                        b.spawn(caption(&f, "Spawn", 17.0, skin, 0.25));
                        keycap(b, &f, "Enter", Some(skin), 3.0, ());
                    });
            });
        });
}

fn arrow(f: &UiFonts, choice: Choice, glyph: &str) -> impl Bundle {
    (
        choice,
        button(Skin::PLAIN, 48.0, 0.0),
        // square: `button` sets the height
        children![(
            Node {
                width: px(46.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
            children![text(glyph, &f.icons, 14.0, MILK)],
        )],
    )
}

fn save(selected: Res<Selected>) {
    let (section, key) = CONFIG;
    if selected.0.is_empty() || crate::config::get(section, key).as_ref() == Some(&selected.0) {
        return;
    }
    if let Err(e) = crate::config::set(section, &[(key, selected.0.clone())]) {
        warn!("saving the spawn point: {e}");
    }
}

/// Moves the camera to the selected segment's view.
fn show(
    selected: Res<Selected>,
    spawns: Res<Spawns>,
    mut label: Query<&mut Text, With<ZoneLabel>>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
    mut shown: Local<Option<Entity>>,
    labels: Query<Entity, With<ZoneLabel>>,
    pips: Query<Entity, With<Pips>>,
    mut commands: Commands,
) {
    // the label spawns a frame after the selection is set
    let entity = labels.iter().next();
    if !selected.is_changed() && *shown == entity {
        return;
    }
    *shown = entity;
    if let Some(view) = spawns.0.get(&selected.0).and_then(|e| e.view) {
        **camera = view.camera();
    }
    for mut text in &mut label {
        let mut name = selected
            .0
            .trim_start_matches("Z_")
            .replace('_', " ")
            .to_lowercase();
        name.make_ascii_uppercase();
        text.0 = name;
    }
    for row in &pips {
        commands
            .entity(row)
            .despawn_related::<Children>()
            .with_children(|row| {
                for zone in spawns.zones() {
                    row.spawn((
                        Node {
                            width: px(22.0),
                            height: px(3.0),
                            border_radius: BorderRadius::all(px(1.5)),
                            ..default()
                        },
                        BackgroundColor(if zone == selected.0 {
                            ACCENT
                        } else {
                            LINE_STRONG
                        }),
                    ));
                }
            });
    }
}

impl Selected {
    /// To the next segment with spawn data, or the previous one, wrapping around.
    fn step(&mut self, spawns: &Spawns, forward: bool) {
        let zones: Vec<&str> = spawns.zones().collect();
        if let Some(at) = zones.iter().position(|z| *z == self.0) {
            let step = if forward { 1 } else { zones.len() - 1 };
            self.0 = zones[(at + step) % zones.len()].to_owned();
        }
    }
}

impl Selected {
    fn spawn(&self, spawns: &Spawns, launch: &mut Launch, mode: &mut NextState<CamMode>) {
        if let Some(spawn) = spawns.0.get(&self.0).and_then(|e| e.spawn) {
            launch.at(spawn.position.into(), spawn.yaw.to_radians());
            mode.set(CamMode::Drone);
        }
    }
}

/// Left / Right, as the on-screen arrows; Enter, as the Spawn button.
fn keys(
    keys: Res<ButtonInput<KeyCode>>,
    spawns: Res<Spawns>,
    mut selected: ResMut<Selected>,
    mut launch: ResMut<Launch>,
    mut mode: ResMut<NextState<CamMode>>,
) {
    if keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter]) {
        selected.spawn(&spawns, &mut launch, &mut mode);
    }
    if keys.just_pressed(KeyCode::ArrowLeft) {
        selected.step(&spawns, false);
    }
    if keys.just_pressed(KeyCode::ArrowRight) {
        selected.step(&spawns, true);
    }
}

fn on_activate(
    activate: On<Activate>,
    choices: Query<&Choice>,
    spawns: Res<Spawns>,
    mut selected: ResMut<Selected>,
    mut launch: ResMut<Launch>,
    mut mode: ResMut<NextState<CamMode>>,
) {
    let Ok(&choice) = choices.get(activate.entity) else {
        return;
    };
    match choice {
        Choice::Previous => selected.step(&spawns, false),
        Choice::Next => selected.step(&spawns, true),
        Choice::Spawn => selected.spawn(&spawns, &mut launch, &mut mode),
    }
}

/// A focused button would also act on Enter and Space.
fn unfocus(focus: Option<ResMut<InputFocus>>) {
    if let Some(mut focus) = focus {
        focus.clear();
    }
}
