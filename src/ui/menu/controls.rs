//! The controls bound to a [`Setting`]: segmented choices (also used for on / off) and sliders. Sliders are
//! `bevy::ui_widgets` (headless); all state lives in the app's resources, and [`sync`] redraws the controls from the
//! settings every frame the menu is open, so keyboard shortcuts and the menu stay in step.

use bevy::{
    picking::hover::Hovered,
    prelude::*,
    text::FontWeight,
    ui::InteractionDisabled,
    ui_widgets::{
        Activate, Button as WButton, Slider, SliderRange, SliderStep, SliderThumb, SliderValue,
        TrackClick, ValueChange,
    },
};

use super::{
    row,
    settings::{Kind, Setting, Settings, Value},
};
use crate::ui::{ACCENT, BEAN, FOAM, LATTE, LINE, LINE_STRONG, MILK, PANEL, UiFonts, label, text};

const SEGMENTS_W: f32 = 140.0;
const THUMB_W: f32 = 8.0;

/// A slider bound to a setting.
#[derive(Component)]
pub(super) struct Control(Setting);

/// One option of a choice (a button setting `.0` to `.1`) or half of a toggle.
#[derive(Component)]
pub(super) struct Segment(Setting, Value);

/// An on / off switch: one button, flipping its setting wherever it's clicked.
#[derive(Component)]
pub(super) struct Toggle(Setting);

/// Text showing a setting's value.
#[derive(Component)]
pub(super) struct ValueLabel(Setting);

/// Rows shown only while DLSS is on.
#[derive(Component)]
pub(super) struct DlssRows;

/// The moving parts of a slider.
#[derive(Component)]
pub(super) enum Part {
    Fill(Setting),
    Thumb(Setting),
}

/// GPU support is known by Startup. Disabled options stay visible without hover feedback.
pub(super) fn disable_options(
    mut commands: Commands,
    settings: Settings,
    segments: Query<(Entity, &Segment)>,
) {
    for (entity, &Segment(s, value)) in &segments {
        if let Value::Choice(i) = value
            && !settings.enabled(s, i)
        {
            commands.entity(entity).insert(InteractionDisabled);
        }
    }
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(on_segment)
        .add_observer(on_toggle)
        .add_observer(on_slider);
}

/// A row of options, one of them lit.
fn segments(
    parent: &mut ChildSpawnerCommands,
    f: &UiFonts,
    s: Setting,
    width: Val,
    options: impl Iterator<Item = (Value, &'static str)>,
) {
    let toggle = matches!(s.spec().kind, Kind::Toggle);
    let mut group = parent.spawn((
        Node {
            width,
            column_gap: px(2.0),
            padding: UiRect::all(px(2.0)),
            border: UiRect::all(px(1.0)),
            border_radius: BorderRadius::all(px(4.0)),
            ..default()
        },
        BorderColor::all(LINE),
    ));
    if toggle {
        group.insert((WButton, Toggle(s), Hovered::default()));
    }
    group.with_children(|group| {
        for (value, caption) in options {
            let mut segment = group.spawn((
                Segment(s, value),
                Hovered::default(),
                Node {
                    flex_grow: 1.0,
                    height: px(26.0),
                    padding: UiRect::horizontal(px(4.0)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border_radius: BorderRadius::all(px(2.0)),
                    ..default()
                },
                BackgroundColor(Color::NONE),
                children![label(
                    f,
                    caption.to_uppercase(),
                    12.0,
                    FOAM,
                    FontWeight::NORMAL,
                    0.06
                )],
            ));
            if !toggle {
                segment.insert(WButton);
            }
        }
    });
}

pub(super) fn toggle(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, name: &str) {
    row(page, f, name, |c| {
        let options = [(Value::Bool(false), "Off"), (Value::Bool(true), "On")];
        segments(c, f, s, px(SEGMENTS_W), options.into_iter());
    });
}

pub(super) fn choice(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, name: &str) {
    row(page, f, name, |c| {
        let options = s.options().iter().enumerate().map(|(i, &option)| {
            // long labels, shortened to fit
            let caption = match option {
                "Ultra Performance" => "Ultra perf",
                "Performance" => "Perf",
                other => other,
            };
            (Value::Choice(i), caption)
        });
        segments(c, f, s, percent(100.0), options);
    });
}

pub(super) fn slider(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, name: &str) {
    let Kind::Slider { min, max, step, .. } = s.spec().kind else {
        unreachable!("{s:?} is not a slider");
    };
    let bar = |width: Val| Node {
        position_type: PositionType::Absolute,
        top: px(11.0),
        left: px(0.0),
        width,
        height: px(4.0),
        border_radius: BorderRadius::all(px(2.0)),
        ..default()
    };
    row(page, f, name, |c| {
        c.spawn((
            Slider {
                track_click: TrackClick::Snap,
                ..default()
            },
            Control(s),
            SliderRange::new(min, max),
            SliderStep(step),
            SliderValue(min),
            Hovered::default(),
            Node {
                flex_grow: 1.0,
                height: px(26.0),
                ..default()
            },
        ))
        .with_children(|track| {
            track.spawn((bar(percent(100.0)), BackgroundColor(LINE)));
            track.spawn((Part::Fill(s), bar(px(0.0)), BackgroundColor(ACCENT)));
            for i in 0..=4 {
                let at = i as f32 / 4.0;
                track.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        top: px(19.0),
                        left: percent(at * 100.0),
                        margin: UiRect::left(px(-at)),
                        width: px(1.0),
                        height: px(4.0),
                        ..default()
                    },
                    BackgroundColor(LINE_STRONG),
                ));
            }
            // the thumb's travel: the track, less its own width
            track
                .spawn(Node {
                    position_type: PositionType::Absolute,
                    top: px(4.0),
                    left: px(0.0),
                    right: px(THUMB_W),
                    height: px(18.0),
                    ..default()
                })
                .with_children(|rail| {
                    rail.spawn((
                        SliderThumb,
                        Part::Thumb(s),
                        Node {
                            position_type: PositionType::Absolute,
                            width: px(THUMB_W),
                            height: percent(100.0),
                            border_radius: BorderRadius::all(px(4.0)),
                            ..default()
                        },
                        BackgroundColor(MILK),
                    ));
                });
        });
        c.spawn((
            Node {
                width: px(80.0),
                justify_content: JustifyContent::FlexEnd,
                ..default()
            },
            children![(ValueLabel(s), text("", &f.mono, 13.0, LATTE))],
        ));
    });
}

fn on_segment(activate: On<Activate>, segments: Query<&Segment>, mut settings: Settings) {
    if let Ok(&Segment(s, value)) = segments.get(activate.entity) {
        settings.set(s, value);
    }
}

fn on_toggle(activate: On<Activate>, toggles: Query<&Toggle>, mut settings: Settings) {
    if let Ok(&Toggle(s)) = toggles.get(activate.entity) {
        let on = settings.get(s) == Value::Bool(true);
        settings.set(s, Value::Bool(!on));
    }
}

fn on_slider(change: On<ValueChange<f32>>, controls: Query<&Control>, mut settings: Settings) {
    if let Ok(control) = controls.get(change.source) {
        settings.set(control.0, Value::Number(change.value));
    }
}

/// Redraws the controls from the settings.
#[allow(clippy::type_complexity)]
pub(super) fn sync(
    mut commands: Commands,
    settings: Settings,
    mut segments: Query<(
        &Segment,
        &Hovered,
        Has<InteractionDisabled>,
        &Children,
        &mut BackgroundColor,
        &ChildOf,
    )>,
    toggles: Query<&Hovered, With<Toggle>>,
    mut captions: Query<(&mut TextColor, &mut TextFont)>,
    sliders: Query<(Entity, &Control, &SliderValue)>,
    mut parts: Query<(&Part, &mut Node), Without<DlssRows>>,
    mut dlss_rows: Query<&mut Node, With<DlssRows>>,
    mut labels: Query<(&ValueLabel, &mut Text)>,
) {
    for (&Segment(s, value), hovered, disabled, children, mut bg, parent) in &mut segments {
        let selected = settings.get(s) == value;
        // a switch's other half lights up with the pointer anywhere on it
        let hovered = toggles.get(parent.parent()).map_or(hovered.0, |t| t.0) && !disabled;
        bg.set_if_neq(BackgroundColor(if selected {
            LATTE
        } else if hovered {
            BEAN
        } else {
            Color::NONE
        }));
        let (color, weight) = if selected {
            (PANEL, FontWeight::SEMIBOLD)
        } else if disabled {
            (LINE_STRONG, FontWeight::NORMAL)
        } else if hovered {
            (MILK, FontWeight::NORMAL)
        } else {
            (FOAM, FontWeight::NORMAL)
        };
        for &child in children {
            if let Ok((mut text_color, mut font)) = captions.get_mut(child) {
                text_color.set_if_neq(TextColor(color));
                if font.weight != weight {
                    font.weight = weight;
                }
            }
        }
    }
    for (entity, control, value) in &sliders {
        let v = settings.get(control.0).number();
        if value.0 != v {
            commands.entity(entity).insert(SliderValue(v));
        }
    }
    for mut node in &mut dlss_rows {
        let display = if settings.using_dlss() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    for (part, mut node) in &mut parts {
        match *part {
            Part::Fill(s) => {
                let width = percent(position(&settings, s));
                if node.width != width {
                    node.width = width;
                }
            }
            Part::Thumb(s) => {
                let left = percent(position(&settings, s));
                if node.left != left {
                    node.left = left;
                }
            }
        }
    }
    for (label, mut text) in &mut labels {
        let value = settings.shown(label.0);
        if text.0 != value {
            text.0 = value;
        }
    }
}

/// Where a slider's value sits in its range, in percent.
fn position(settings: &Settings, s: Setting) -> f32 {
    let Kind::Slider { min, max, .. } = s.spec().kind else {
        return 0.0;
    };
    let v = settings.get(s).number();
    ((v - min) / (max - min)).clamp(0.0, 1.0) * 100.0
}
