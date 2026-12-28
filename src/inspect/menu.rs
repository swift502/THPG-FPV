//! The debug menu (Tab): every inspection mode as a button, with its key if it has one. It opens only with no mode on;
//! a click turns one on and closes the menu.

use bevy::{input_focus::InputFocus, prelude::*, ui_widgets::Activate};

use super::{Inspect, Mode};
use crate::ui::{LINE, PANEL, Skin, UiFonts, button, caption, eyebrow, keycap, shadow};

pub fn plugin(app: &mut App) {
    app.init_resource::<DebugMenu>()
        .add_systems(Update, rebuild)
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
                    row_gap: px(4.0),
                    padding: UiRect::axes(px(18.0), px(16.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
                shadow(8.0, 32.0),
            ))
            .with_children(|panel| {
                panel
                    .spawn(Node {
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        margin: UiRect::bottom(px(8.0)),
                        ..default()
                    })
                    .with_children(|head| {
                        head.spawn(eyebrow(&f, "Debug"));
                        keycap(head, &f, "Tab", None, 6.0, ());
                    });
                // those with a key first, each group by name
                let mut modes = Mode::ALL;
                modes.sort_by_key(|m| (m.key().is_none(), m.name()));
                for mode in modes {
                    let skin = Skin::PLAIN;
                    panel
                        .spawn((Entry(mode), button(skin, 34.0, 12.0)))
                        .insert(Node {
                            height: px(34.0),
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(12.0)),
                            border: UiRect::all(px(1.0)),
                            border_radius: BorderRadius::all(px(3.0)),
                            ..default()
                        })
                        .with_children(|b| {
                            b.spawn(caption(&f, mode.name(), 12.0, skin, 0.12));
                            if let Some(key) = mode.key_name() {
                                keycap(b, &f, key, Some(skin), 3.0, ());
                            }
                        });
                }
            });
        });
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
