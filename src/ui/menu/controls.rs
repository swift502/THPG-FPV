//! The controls bound to a [`Setting`]: toggles, sliders and dropdowns. They are `bevy::ui_widgets` (headless:
//! their state lives in the app's resources); [`sync`] redraws them from the settings every frame the menu is
//! open, so keyboard shortcuts and the menu stay in step.

use bevy::{
    picking::hover::Hovered,
    prelude::*,
    ui::{Checked, InteractionDisabled},
    ui_widgets::{
        Activate, Button as WButton, Checkbox, Slider, SliderRange, SliderStep, SliderThumb,
        SliderValue, TrackClick, ValueChange,
    },
};

use super::settings::{Kind, Setting, Settings, Value};
use crate::ui::{
    ACCENT, BUTTON_HOVER, CONTROL, CONTROL_BORDER, HoverBg, MUTED, PANEL, PANEL_BORDER, SELECTED,
    SLIDER_W, TEXT, TOGGLE_ON, TRACK, UiFonts, icon, row, text,
};

const TOGGLE_W: f32 = 40.0;
const TOGGLE_H: f32 = 20.0;
const KNOB: f32 = 14.0;
const THUMB: f32 = 14.0;
const DROPDOWN_W: f32 = 180.0;

/// A widget bound to a setting.
#[derive(Component)]
pub(super) struct Control(Setting);

/// Text showing a setting's value.
#[derive(Component)]
pub(super) struct ValueLabel(Setting);

/// Rows shown only while DLSS is on.
#[derive(Component)]
pub(super) struct DlssRows;

/// The moving parts of a setting's toggle or slider.
#[derive(Component)]
pub(super) enum Part {
    Knob(Setting),
    Fill(Setting),
    Thumb(Setting),
}

/// A dropdown: its head and its list of options, open or not.
#[derive(Component)]
pub(super) struct Dropdown(Setting);

#[derive(Component)]
pub(super) struct DropdownList(Setting);

#[derive(Component)]
pub(super) struct DropdownOption(Setting, usize);

/// An option's text, lit while it is the setting's value.
#[derive(Component)]
pub(super) struct OptionText(Setting, usize);

/// GPU support is known by Startup. Disabled options stay visible without hover feedback.
pub(super) fn disable_options(
    mut commands: Commands,
    settings: Settings,
    options: Query<(Entity, &DropdownOption)>,
) {
    for (entity, &DropdownOption(s, i)) in &options {
        if !settings.enabled(s, i) {
            commands
                .entity(entity)
                .insert(InteractionDisabled)
                .remove::<HoverBg>();
        }
    }
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(on_toggle)
        .add_observer(on_slider)
        .add_observer(on_dropdown);
}

pub(super) fn toggle(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    let inset = (TOGGLE_H - KNOB) / 2.0;
    row(page, f, label, |c| {
        c.spawn((
            Checkbox,
            Control(s),
            Hovered::default(),
            Node {
                width: px(TOGGLE_W),
                height: px(TOGGLE_H),
                border_radius: BorderRadius::all(px(TOGGLE_H / 2.0)),
                ..default()
            },
            BackgroundColor(CONTROL_BORDER),
            children![(
                Part::Knob(s),
                Node {
                    position_type: PositionType::Absolute,
                    top: px(inset),
                    left: px(inset),
                    width: px(KNOB),
                    height: px(KNOB),
                    border_radius: BorderRadius::all(px(KNOB / 2.0)),
                    ..default()
                },
                BackgroundColor(TEXT),
            )],
        ));
    });
}

pub(super) fn slider(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    let Kind::Slider { min, max, step, .. } = s.spec().kind else {
        unreachable!("{s:?} is not a slider");
    };
    let bar = |left, width: Val| Node {
        position_type: PositionType::Absolute,
        top: px(8.0),
        left,
        width,
        height: px(4.0),
        border_radius: BorderRadius::all(px(2.0)),
        ..default()
    };
    row(page, f, label, |c| {
        c.spawn((
            ValueLabel(s),
            text("", &f.regular, 13.0, TEXT),
            Node {
                min_width: px(110.0),
                justify_content: JustifyContent::FlexEnd,
                ..default()
            },
            TextLayout::justify(Justify::Right),
        ));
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
                width: px(SLIDER_W),
                height: px(20.0),
                ..default()
            },
            children![
                (bar(px(0.0), percent(100.0)), BackgroundColor(TRACK)),
                (
                    Part::Fill(s),
                    bar(px(0.0), px(0.0)),
                    BackgroundColor(ACCENT)
                ),
                (
                    SliderThumb,
                    Part::Thumb(s),
                    Node {
                        position_type: PositionType::Absolute,
                        top: px((20.0 - THUMB) / 2.0),
                        left: px(0.0),
                        width: px(THUMB),
                        height: px(THUMB),
                        border: UiRect::all(px(1.0)),
                        border_radius: BorderRadius::all(px(THUMB / 2.0)),
                        ..default()
                    },
                    BackgroundColor(CONTROL),
                    BorderColor::all(CONTROL_BORDER),
                ),
            ],
        ));
    });
}

pub(super) fn dropdown(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    row(page, f, label, |c| {
        c.spawn((
            Dropdown(s),
            Hovered::default(),
            Node {
                width: px(DROPDOWN_W),
                ..default()
            },
        ))
        .with_children(|d| {
            d.spawn((
                WButton,
                Control(s),
                Hovered::default(),
                HoverBg {
                    normal: CONTROL,
                    hover: BUTTON_HOVER,
                },
                Node {
                    width: percent(100.0),
                    height: px(32.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::horizontal(px(12.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(CONTROL),
                BorderColor::all(CONTROL_BORDER),
                children![
                    (ValueLabel(s), text("", &f.regular, 13.0, TEXT)),
                    text(icon::CHEVRON_DOWN, &f.icons, 10.0, MUTED),
                ],
            ));
            d.spawn((
                DropdownList(s),
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    top: px(36.0),
                    left: px(0.0),
                    width: percent(100.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(px(4.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_BORDER),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.5),
                    px(0.0),
                    px(4.0),
                    px(0.0),
                    px(12.0),
                ),
                GlobalZIndex(100),
            ))
            .with_children(|list| {
                for (i, &option) in s.options().iter().enumerate() {
                    list.spawn((
                        WButton,
                        DropdownOption(s, i),
                        Hovered::default(),
                        HoverBg {
                            normal: Color::NONE,
                            hover: SELECTED,
                        },
                        Node {
                            padding: UiRect::axes(px(10.0), px(6.0)),
                            border_radius: BorderRadius::all(px(4.0)),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        children![(OptionText(s, i), text(option, &f.regular, 13.0, TEXT))],
                    ));
                }
            });
        });
    });
}

fn on_toggle(change: On<ValueChange<bool>>, controls: Query<&Control>, mut settings: Settings) {
    if let Ok(control) = controls.get(change.source) {
        settings.set(control.0, Value::Bool(change.value));
    }
}

fn on_slider(change: On<ValueChange<f32>>, controls: Query<&Control>, mut settings: Settings) {
    if let Ok(control) = controls.get(change.source) {
        settings.set(control.0, Value::Number(change.value));
    }
}

/// An option sets its value and closes the list; a dropdown's head opens its list, closing any other.
fn on_dropdown(
    activate: On<Activate>,
    heads: Query<&Control, With<WButton>>,
    options: Query<&DropdownOption>,
    mut lists: Query<(&DropdownList, &mut Node)>,
    mut settings: Settings,
) {
    let open = if let Ok(&DropdownOption(s, i)) = options.get(activate.entity) {
        settings.set(s, Value::Choice(i));
        None
    } else if let Ok(head) = heads.get(activate.entity) {
        Some(head.0)
    } else {
        return;
    };
    for (list, mut node) in &mut lists {
        let display = if Some(list.0) == open && node.display == Display::None {
            Display::Flex
        } else {
            Display::None
        };
        node.display = display;
    }
}

/// A click outside an open dropdown closes it.
pub(super) fn close_dropdowns(
    mouse: Res<ButtonInput<MouseButton>>,
    dropdowns: Query<(&Dropdown, &Hovered)>,
    mut lists: Query<(&DropdownList, &mut Node)>,
) {
    if !mouse.get_just_pressed().any(|_| true) {
        return;
    }
    for (list, mut node) in &mut lists {
        let hovered = dropdowns.iter().any(|(d, h)| d.0 == list.0 && h.0);
        if !hovered && node.display != Display::None {
            node.display = Display::None;
        }
    }
}

/// Closes every dropdown list.
pub(super) fn fold_dropdowns(mut lists: Query<&mut Node, With<DropdownList>>) {
    for mut list in &mut lists {
        list.display = Display::None;
    }
}

/// Redraws the controls from the settings.
#[allow(clippy::too_many_arguments)]
pub(super) fn sync(
    mut commands: Commands,
    settings: Settings,
    mut toggles: Query<(Entity, &Control, Has<Checked>, &mut BackgroundColor), With<Checkbox>>,
    sliders: Query<(Entity, &Control, &SliderValue)>,
    mut parts: Query<(&Part, &mut Node), Without<DlssRows>>,
    mut dlss_rows: Query<&mut Node, With<DlssRows>>,
    mut labels: Query<(&ValueLabel, &mut Text)>,
    mut options: Query<(&OptionText, &mut TextColor)>,
) {
    for (entity, control, checked, mut track) in &mut toggles {
        let on = settings.get(control.0).on();
        if on != checked {
            if on {
                commands.entity(entity).insert(Checked);
            } else {
                commands.entity(entity).remove::<Checked>();
            }
        }
        track.set_if_neq(BackgroundColor(if on { TOGGLE_ON } else { CONTROL_BORDER }));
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
            Part::Knob(s) => {
                let inset = (TOGGLE_H - KNOB) / 2.0;
                let on = settings.get(s).on();
                let left = px(if on { TOGGLE_W - KNOB - inset } else { inset });
                if node.left != left {
                    node.left = left;
                }
            }
            Part::Fill(s) => {
                let width = px(thumb_offset(&settings, s) + THUMB / 2.0);
                if node.width != width {
                    node.width = width;
                }
            }
            Part::Thumb(s) => {
                let left = px(thumb_offset(&settings, s));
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
    for (&OptionText(s, i), mut color) in &mut options {
        let selected = settings.get(s).choice() == i;
        color.set_if_neq(TextColor(if !settings.enabled(s, i) {
            MUTED
        } else if selected {
            ACCENT
        } else {
            TEXT
        }));
    }
}

/// How far a slider's thumb sits from the left end.
fn thumb_offset(settings: &Settings, s: Setting) -> f32 {
    let Kind::Slider { min, max, .. } = s.spec().kind else {
        return 0.0;
    };
    let v = settings.get(s).number();
    ((v - min) / (max - min)).clamp(0.0, 1.0) * (SLIDER_W - THUMB)
}
