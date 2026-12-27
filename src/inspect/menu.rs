//! The debug menu (F): every inspection mode as a button, with its key if it has one. It opens only with no mode on; a
//! click turns one on and closes the menu.

use bevy::{
    input_focus::InputFocus,
    picking::hover::Hovered,
    prelude::*,
    ui_widgets::{Activate, Button as WButton},
};

use super::{Inspect, Mode};
use crate::ui::{BUTTON_HOVER, CONTROL, HoverBg, MUTED, PANEL, PANEL_BORDER, TEXT, UiFonts, text};

pub fn plugin(app: &mut App) {
    app.init_resource::<DebugMenu>()
        .add_systems(Update, (rebuild, hover))
        .add_observer(on_activate);
}

/// Whether the menu is open; it needs the cursor.
#[derive(Resource, Default, PartialEq)]
pub struct DebugMenu(pub bool);

#[derive(Component)]
struct Root;

#[derive(Component)]
struct Entry(Mode);

fn rebuild(
    mut commands: Commands,
    menu: Res<DebugMenu>,
    f: Res<UiFonts>,
    roots: Query<Entity, With<Root>>,
    focus: Option<ResMut<InputFocus>>,
) {
    if !menu.is_changed() {
        return;
    }
    for root in &roots {
        commands.entity(root).despawn();
    }
    if !menu.0 {
        // a focused button would also act on Space
        if let Some(mut focus) = focus {
            focus.clear();
        }
        return;
    }
    commands
        .spawn((
            Root,
            Pickable::IGNORE,
            GlobalZIndex(10),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: px(280.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2.0),
                    padding: UiRect::all(px(10.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_BORDER),
            ))
            .with_children(|panel| {
                panel.spawn((
                    Node {
                        margin: UiRect::new(px(8.0), px(8.0), px(2.0), px(6.0)),
                        ..default()
                    },
                    children![text("Debug  (F closes)", &f.semibold, 13.0, MUTED)],
                ));
                // those with a key first, each group by name
                let mut modes = Mode::ALL;
                modes.sort_by_key(|m| (m.key().is_none(), m.name()));
                for mode in modes {
                    let label = match mode.key_name() {
                        Some(key) => format!("{} ({key})", mode.name()),
                        None => mode.name().to_owned(),
                    };
                    panel.spawn((
                        WButton,
                        Entry(mode),
                        Hovered::default(),
                        HoverBg {
                            normal: CONTROL,
                            hover: BUTTON_HOVER,
                        },
                        Node {
                            padding: UiRect::axes(px(12.0), px(7.0)),
                            border_radius: BorderRadius::all(px(6.0)),
                            ..default()
                        },
                        BackgroundColor(CONTROL),
                        children![text(label, &f.regular, 14.0, TEXT)],
                    ));
                }
            });
        });
}

fn hover(mut buttons: Query<(&HoverBg, &Hovered, &mut BackgroundColor), With<Entry>>) {
    for (colors, hovered, mut bg) in &mut buttons {
        bg.set_if_neq(BackgroundColor(if hovered.0 {
            colors.hover
        } else {
            colors.normal
        }));
    }
}

fn on_activate(
    activate: On<Activate>,
    entries: Query<&Entry>,
    mut inspect: ResMut<Inspect>,
    mut menu: ResMut<DebugMenu>,
) {
    let Ok(&Entry(mode)) = entries.get(activate.entity) else {
        return;
    };
    inspect.set_mode(Some(mode));
    menu.0 = false;
}
