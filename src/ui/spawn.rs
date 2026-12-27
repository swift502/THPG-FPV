//! Spawn selection, where the app starts: the camera shows a segment from its view point, with arrows to the other
//! segments that have spawn data (`data/spawns.json`), which the Left and Right keys also step through, and a Spawn button (or Enter), which flies the drone from it. Without any
//! spawn data it logs an error and leaves for the free camera at the origin.

use bevy::{
    camera_controller::free_camera::FreeCameraState,
    input::InputSystems,
    input_focus::{InputFocus, InputFocusSystems},
    picking::hover::Hovered,
    prelude::*,
    ui_widgets::{Activate, Button as WButton},
};

use crate::{
    fpv::drone::{CamMode, Launch},
    ui::{ACCENT, ACCENT_HOVER, HoverBg, PANEL, PANEL_BORDER, SELECTED, TEXT, UiFonts, icon, text},
    world::{WorldManifest, spawns::Spawns},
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
            (keys.run_if(crate::ui::menu::controls_active), show, hover)
                .chain()
                .run_if(in_state(CamMode::Spawn)),
        )
        .add_observer(on_activate);
}

/// The segment shown, kept between visits.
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

/// The camera gets the free camera's lens, and the bar along the bottom appears.
fn enter(
    mut commands: Commands,
    f: Res<UiFonts>,
    spawns: Res<Spawns>,
    manifest: Res<WorldManifest>,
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
        let start = spawns.zones().find(|z| *z == manifest.start_zone);
        selected.0 = start.unwrap_or(first).to_owned();
    }
    // places the camera and writes the name
    selected.set_changed();

    commands
        .spawn((
            DespawnOnExit(CamMode::Spawn),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                // above the lighting bake bar
                bottom: px(90.0),
                width: percent(100.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: px(10.0),
                    padding: UiRect::all(px(12.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_BORDER),
            ))
            .with_children(|panel| {
                panel
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(12.0),
                        ..default()
                    })
                    .with_children(|row| {
                        row.spawn(arrow(&f, Choice::Previous, icon::CHEVRON_LEFT));
                        row.spawn((
                            Node {
                                width: px(240.0),
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            children![(ZoneLabel, text("", &f.semibold, 22.0, TEXT))],
                        ));
                        row.spawn(arrow(&f, Choice::Next, icon::CHEVRON_RIGHT));
                    });
                panel.spawn((
                    WButton,
                    Choice::Spawn,
                    Hovered::default(),
                    HoverBg {
                        normal: ACCENT,
                        hover: ACCENT_HOVER,
                    },
                    Node {
                        width: percent(100.0),
                        justify_content: JustifyContent::Center,
                        padding: UiRect::vertical(px(8.0)),
                        border_radius: BorderRadius::all(px(6.0)),
                        ..default()
                    },
                    BackgroundColor(ACCENT),
                    children![text("Spawn", &f.semibold, 16.0, PANEL)],
                ));
            });
        });
}

fn arrow(f: &UiFonts, choice: Choice, glyph: &str) -> impl Bundle {
    (
        WButton,
        choice,
        Hovered::default(),
        HoverBg {
            normal: Color::NONE,
            hover: SELECTED,
        },
        Node {
            width: px(40.0),
            height: px(40.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border_radius: BorderRadius::all(px(6.0)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        children![text(glyph, &f.icons, 16.0, TEXT)],
    )
}

/// Moves the camera to the selected segment's view.
fn show(
    selected: Res<Selected>,
    spawns: Res<Spawns>,
    mut label: Query<&mut Text, With<ZoneLabel>>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
    mut shown: Local<Option<Entity>>,
    labels: Query<Entity, With<ZoneLabel>>,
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
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        text.0 = name;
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

fn hover(mut buttons: Query<(&HoverBg, &Hovered, &mut BackgroundColor), With<Choice>>) {
    for (colors, hovered, mut bg) in &mut buttons {
        bg.set_if_neq(BackgroundColor(if hovered.0 {
            colors.hover
        } else {
            colors.normal
        }));
    }
}

/// A focused button would also act on Enter and Space.
fn unfocus(focus: Option<ResMut<InputFocus>>) {
    if let Some(mut focus) = focus {
        focus.clear();
    }
}
