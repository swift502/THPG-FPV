//! The look shared by the pause menu, the launcher and the HUD: the GitHub Copilot app's dark theme, Windows'
//! Segoe UI fonts with Segoe MDL2 Assets icons, and the pieces every screen builds from.

mod hud;
pub mod menu;
mod spawn;
pub mod window_icon;

use bevy::{
    prelude::*,
    text::{FontSize, FontSource},
};

/// The game's UI. The launcher adds the pieces it uses itself.
pub fn plugin(app: &mut App) {
    app.add_plugins((
        hud::plugin,
        menu::plugin,
        spawn::plugin,
        window_icon::plugin,
    ));
}

pub const PANEL: Color = Color::srgb_u8(0x1e, 0x17, 0x14);
pub const PANEL_BORDER: Color = Color::srgb_u8(0x39, 0x31, 0x2c);
pub const DIVIDER: Color = Color::srgb_u8(0x2e, 0x27, 0x22);
pub const SELECTED: Color = Color::srgb_u8(0x28, 0x22, 0x1d);
pub const CARD: Color = Color::srgb_u8(0x25, 0x1e, 0x1a);
pub const TEXT: Color = Color::srgb_u8(0xd4, 0xc4, 0xb0);
pub const MUTED: Color = Color::srgb_u8(0x9b, 0x97, 0x80);
pub const CONTROL: Color = Color::srgb_u8(0x23, 0x1c, 0x1a);
pub const CONTROL_BORDER: Color = Color::srgb_u8(0x48, 0x3f, 0x38);
pub const BUTTON_BORDER: Color = Color::srgb_u8(0x3c, 0x34, 0x2f);
pub const BUTTON_HOVER: Color = Color::srgb_u8(0x2d, 0x26, 0x22);
pub const TRACK: Color = Color::srgb_u8(0x35, 0x2d, 0x28);
pub const ACCENT: Color = Color::srgb_u8(0x86, 0xb1, 0xd0);
pub const ACCENT_HOVER: Color = Color::srgb_u8(0x9c, 0xc2, 0xde);
pub const TOGGLE_ON: Color = Color::srgb_u8(0x89, 0xa0, 0xd2);
pub const GOOD: Color = Color::srgb_u8(0x6e, 0xc0, 0x8a);
pub const WARN: Color = Color::srgb_u8(0xe0, 0x6c, 0x6c);
pub const CLOSE_HOVER: Color = Color::srgb_u8(0xc4, 0x2b, 0x1c);

/// Segoe MDL2 Assets glyphs.
pub mod icon {
    pub const SETTINGS: &str = "\u{E713}";
    pub const DISPLAY: &str = "\u{E7F4}";
    pub const GRAPHICS: &str = "\u{E790}";
    pub const KEYBOARD: &str = "\u{E765}";
    pub const QUIT: &str = "\u{E7E8}";
    pub const CLOSE: &str = "\u{E711}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CHEVRON_LEFT: &str = "\u{E76B}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const MORE: &str = "\u{E712}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const CHROME_CLOSE: &str = "\u{E8BB}";
}

/// Vertical padding of a setting row.
pub const ROW_PAD: f32 = 5.0;
/// The space above a section heading.
pub const HEADING_GAP: f32 = 20.0;
/// A slider's width, also the lighting bake bar's.
pub const SLIDER_W: f32 = 200.0;

#[derive(Resource)]
pub struct UiFonts {
    pub regular: Handle<Font>,
    pub semibold: Handle<Font>,
    pub icons: Handle<Font>,
}

impl FromWorld for UiFonts {
    fn from_world(world: &mut World) -> Self {
        let mut fonts = world.resource_mut::<Assets<Font>>();
        let mut load = |file: &str| {
            std::fs::read(format!("C:/Windows/Fonts/{file}"))
                .map(|bytes| fonts.add(Font::from_bytes(bytes)))
                .unwrap_or_default()
        };
        Self {
            regular: load("segoeui.ttf"),
            semibold: load("seguisb.ttf"),
            icons: load("segmdl2.ttf"),
        }
    }
}

pub fn text(
    content: impl Into<String>,
    font: &Handle<Font>,
    size: f32,
    color: Color,
) -> impl Bundle {
    (
        Text::new(content),
        TextFont {
            font: FontSource::Handle(font.clone()),
            font_size: FontSize::Px(size),
            ..default()
        },
        TextColor(color),
    )
}

/// A section heading.
pub fn heading(page: &mut ChildSpawnerCommands, f: &UiFonts, label: &str) {
    page.spawn((
        Node {
            margin: UiRect::new(px(0.0), px(0.0), px(HEADING_GAP), px(4.0)),
            ..default()
        },
        children![text(label, &f.semibold, 13.0, MUTED)],
    ));
}

/// A row: label on the left, `control` on the right.
pub fn row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    label: &str,
    control: impl FnOnce(&mut ChildSpawnerCommands),
) {
    page.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        column_gap: px(16.0),
        padding: UiRect::vertical(px(ROW_PAD)),
        ..default()
    })
    .with_children(|r| {
        r.spawn((
            Node {
                flex_direction: FlexDirection::Column,
                flex_shrink: 1.0,
                ..default()
            },
            children![text(label, &f.semibold, 14.0, TEXT)],
        ));
        r.spawn(Node {
            align_items: AlignItems::Center,
            column_gap: px(12.0),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(control);
    });
}

/// A thin progress bar `width` wide; `fill` marks the part whose width shows the progress.
pub fn progress_bar(width: Val, fill: impl Component) -> impl Bundle {
    (
        Node {
            width,
            height: px(4.0),
            border_radius: BorderRadius::all(px(2.0)),
            ..default()
        },
        BackgroundColor(TRACK),
        children![(
            fill,
            Node {
                width: percent(0.0),
                height: percent(100.0),
                border_radius: BorderRadius::all(px(2.0)),
                ..default()
            },
            BackgroundColor(ACCENT),
        )],
    )
}

/// A button's background, normally and under the pointer.
#[derive(Component)]
pub struct HoverBg {
    pub normal: Color,
    pub hover: Color,
}
