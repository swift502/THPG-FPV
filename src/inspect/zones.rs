//! Zone mode (Z): a panel with the row of `zone_display.json` for the segment the camera is in, see
//! [`crate::world::zones`]. Up / Down pick a segment, Left / Right change how it draws, Enter gives the camera's cell
//! (outlined) to the picked segment, growing the grid if the cell is outside it. Both save at once.

use bevy::{prelude::*, shape::Aabb3d, text::FontSize};

use super::{Inspect, Mode};
use crate::world::zones::{CELL, CellGrid, CurrentZone, Segments, ZoneDisplay, ZoneMode, cell_of};

/// The picked segment, kept while the panel is closed.
#[derive(Resource, Default)]
pub(super) struct Picked(usize);

/// The panel's parts.
#[derive(Component)]
pub(super) enum PanelPart {
    Root,
    Header,
    /// A segment's row.
    Row(usize),
    /// A segment's name.
    Name(usize),
    /// A segment's box for one mode, and its label.
    Cell(usize, ZoneMode),
    Label(usize, ZoneMode),
}

const PANEL_TEXT: Color = Color::srgb(1.0, 1.0, 0.6);
const PANEL_DIM: Color = Color::srgba(1.0, 1.0, 1.0, 0.25);

const MODES: [ZoneMode; 4] = [ZoneMode::Off, ZoneMode::Lod, ZoneMode::Full, ZoneMode::Both];

fn label(mode: ZoneMode) -> &'static str {
    match mode {
        ZoneMode::Off => "Off",
        ZoneMode::Lod => "LOD",
        ZoneMode::Full => "Full",
        ZoneMode::Both => "Both",
    }
}

/// A box's colour when it's the zone's mode.
fn box_colour(mode: ZoneMode) -> Color {
    match mode {
        ZoneMode::Off => Color::srgb(0.35, 0.35, 0.38),
        ZoneMode::Lod => Color::srgb(0.15, 0.4, 0.85),
        ZoneMode::Full => Color::srgb(0.15, 0.6, 0.25),
        ZoneMode::Both => Color::srgb(0.6, 0.3, 0.75),
    }
}

/// A grid: a row per segment, its name and a box per mode, the zone's mode filled in.
pub(super) fn spawn_panel(mut commands: Commands, segments: Res<Segments>) {
    let font = |size: f32| TextFont {
        font_size: FontSize::Px(size),
        ..default()
    };
    commands
        .spawn((
            PanelPart::Root,
            Visibility::Hidden,
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.7)),
            Node {
                position_type: PositionType::Absolute,
                top: px(10.0),
                right: px(10.0),
                width: px(360.0),
                padding: UiRect::all(px(8.0)),
                flex_direction: FlexDirection::Column,
                row_gap: px(2.0),
                ..default()
            },
        ))
        .with_children(|panel| {
            panel.spawn((
                PanelPart::Header,
                Text::default(),
                font(15.0),
                TextColor(PANEL_TEXT),
                Node {
                    margin: UiRect::bottom(px(6.0)),
                    ..default()
                },
            ));
            for (i, name) in segments.names.iter().enumerate() {
                panel
                    .spawn((
                        PanelPart::Row(i),
                        BackgroundColor(Color::NONE),
                        Node {
                            align_items: AlignItems::Center,
                            column_gap: px(4.0),
                            padding: UiRect::axes(px(4.0), px(1.0)),
                            ..default()
                        },
                    ))
                    .with_children(|row| {
                        row.spawn((
                            PanelPart::Name(i),
                            Text::new(name.trim_start_matches("Z_")),
                            font(15.0),
                            TextColor(PANEL_TEXT),
                            Node {
                                width: px(120.0),
                                ..default()
                            },
                        ));
                        for mode in MODES {
                            row.spawn((
                                PanelPart::Cell(i, mode),
                                BackgroundColor(Color::NONE),
                                Node {
                                    width: px(46.0),
                                    justify_content: JustifyContent::Center,
                                    padding: UiRect::vertical(px(1.0)),
                                    border_radius: BorderRadius::all(px(4.0)),
                                    ..default()
                                },
                            ))
                            .with_child((
                                PanelPart::Label(i, mode),
                                Text::new(label(mode)),
                                font(13.0),
                                TextColor(PANEL_DIM),
                            ));
                        }
                    });
            }
        });
}

/// Up / Down: pick a segment. Left / Right: how it draws from the camera's segment. Enter: give the camera's cell to
/// it.
pub(super) fn edit(
    keys: Res<ButtonInput<KeyCode>>,
    mut picked: ResMut<Picked>,
    mut current: ResMut<CurrentZone>,
    segments: Res<Segments>,
    mut display: ResMut<ZoneDisplay>,
    mut grid: ResMut<CellGrid>,
    camera: Single<&Transform, With<Camera3d>>,
) {
    let count = segments.names.len();
    if keys.just_pressed(KeyCode::ArrowDown) {
        picked.0 = (picked.0 + 1) % count;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        picked.0 = (picked.0 + count - 1) % count;
    }
    if keys.just_pressed(KeyCode::Enter) {
        grid.set(cell_of(camera.translation), picked.0, &segments);
        current.0 = Some(picked.0);
    }
    let step = match (
        keys.just_pressed(KeyCode::ArrowLeft),
        keys.just_pressed(KeyCode::ArrowRight),
    ) {
        (true, false) => MODES.len() - 1,
        (false, true) => 1,
        _ => return,
    };
    let Some(here) = current.0 else { return };
    let (here, zone) = (&segments.names[here], &segments.names[picked.0]);
    let now = display.mode(here, zone);
    let i = MODES.iter().position(|m| *m == now).unwrap_or(0);
    let mode = MODES[(i + step) % MODES.len()];
    display.set(&segments, here, zone, mode);
}

/// Shows the panel in zone mode, and outlines the camera's cell.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn show_panel(
    inspect: Res<Inspect>,
    picked: Res<Picked>,
    current: Res<CurrentZone>,
    segments: Res<Segments>,
    display: Res<ZoneDisplay>,
    camera: Single<&Transform, With<Camera3d>>,
    mut gizmos: Gizmos,
    mut parts: Query<(
        &PanelPart,
        Option<&mut Visibility>,
        Option<&mut Text>,
        Option<&mut TextColor>,
        Option<&mut BackgroundColor>,
    )>,
) {
    let open = inspect.mode == Some(Mode::Zones);
    let cell = cell_of(camera.translation);
    if open {
        gizmos.aabb_3d(
            Aabb3d::new((cell.as_vec3() + 0.5) * CELL, Vec3::splat(CELL / 2.0)),
            Transform::IDENTITY,
            Color::WHITE,
        );
    }
    let name = segments.names[picked.0].trim_start_matches("Z_");
    let here = current.0.map(|h| &segments.names[h]);
    let mode = |s: usize| here.map(|h| display.mode(h, &segments.names[s]));
    let mut header = match here {
        None => format!("ZONES  no cell grid\nEnter: cell to {name}  Z / Tab close"),
        Some(here) => {
            let count = |m| {
                (0..segments.names.len())
                    .filter(|&s| {
                        mode(s) == Some(m)
                            || (mode(s) == Some(ZoneMode::Both) && m != ZoneMode::Off)
                    })
                    .count()
            };
            format!(
                "ZONES  in {}\n{} off  {} LOD  {} full\ncell {} {} {}\nUp/Down zone  Left/Right mode  Z / Tab close\nEnter: cell to {name}",
                here.trim_start_matches("Z_"),
                count(ZoneMode::Off),
                count(ZoneMode::Lod),
                count(ZoneMode::Full),
                cell.x,
                cell.y,
                cell.z,
            )
        }
    };
    for (part, visibility, text, colour, background) in &mut parts {
        match *part {
            PanelPart::Root => {
                if let Some(mut v) = visibility {
                    v.set_if_neq(if open {
                        Visibility::Inherited
                    } else {
                        Visibility::Hidden
                    });
                }
            }
            PanelPart::Header => {
                if let Some(mut text) = text
                    && text.0 != header
                {
                    text.0 = std::mem::take(&mut header);
                }
            }
            PanelPart::Row(s) => {
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if s == picked.0 {
                        Color::srgba(1.0, 1.0, 1.0, 0.15)
                    } else {
                        Color::NONE
                    }));
                }
            }
            PanelPart::Name(s) => {
                if let Some(mut c) = colour {
                    let own = current.0 == Some(s);
                    c.set_if_neq(TextColor(if own { Color::WHITE } else { PANEL_TEXT }));
                }
            }
            PanelPart::Cell(s, m) => {
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if mode(s) == Some(m) {
                        box_colour(m)
                    } else {
                        Color::NONE
                    }));
                }
            }
            PanelPart::Label(s, m) => {
                if let Some(mut c) = colour {
                    c.set_if_neq(TextColor(if mode(s) == Some(m) {
                        Color::WHITE
                    } else {
                        PANEL_DIM
                    }));
                }
            }
        }
    }
}
