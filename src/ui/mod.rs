//! The look shared by the pause menu, the launcher and the HUD: espresso panels with round corners; sharp tabs,
//! buttons, option boxes and gauges; Windows' Bahnschrift (condensed capitals for labels), Consolas for numbers and
//! Segoe MDL2 Assets icons; and the pieces every screen builds from, with a pointing hand cursor over anything
//! clickable. Alphas are Bevy's (blended in linear light).

pub mod capture;
mod hud;
pub mod menu;
mod spawn;
pub mod window_icon;

use bevy::{
    picking::hover::Hovered,
    prelude::*,
    text::{FontSize, FontSource, FontWeight, LetterSpacing},
    ui::InteractionDisabled,
    ui_widgets::{Button as WButton, Slider},
    window::{CursorIcon, PrimaryWindow, SystemCursorIcon},
};

/// The game's UI. The launcher adds the pieces it uses itself.
pub fn plugin(app: &mut App) {
    app.add_plugins((
        capture::plugin,
        hud::plugin,
        menu::plugin,
        spawn::plugin,
        window_icon::plugin,
    ))
    .add_plugins(widget_plugin);
}

pub const PANEL: Color = Color::srgb_u8(0x1e, 0x17, 0x14);
pub const ROAST: Color = Color::srgb_u8(0x25, 0x1e, 0x1a);
pub const BEAN: Color = Color::srgb_u8(0x2e, 0x26, 0x22);
pub const LINE: Color = Color::srgb_u8(0x3c, 0x33, 0x2d);
pub const LINE_STRONG: Color = Color::srgb_u8(0x52, 0x47, 0x40);
pub const MILK: Color = Color::srgb_u8(0xe6, 0xd8, 0xc5);
pub const LATTE: Color = Color::srgb_u8(0xc2, 0xac, 0x93);
pub const FOAM: Color = Color::srgb_u8(0x96, 0x8a, 0x78);
pub const ACCENT: Color = Color::srgb_u8(0xdb, 0xa5, 0x6b);
pub const ACCENT_HOVER: Color = Color::srgb_u8(0xe9, 0xb8, 0x81);
pub const GOOD: Color = Color::srgb_u8(0x9c, 0xc0, 0x8a);
pub const WARN: Color = Color::srgb_u8(0xe0, 0x7a, 0x6c);
pub const CLOSE_HOVER: Color = Color::srgb_u8(0xc4, 0x2b, 0x1c);
/// The see-through boxes over the game.
pub const HUD: Color = Color::srgba_u8(0x1e, 0x17, 0x14, 237);

/// Segoe MDL2 Assets glyphs.
pub mod icon {
    pub const CLOSE: &str = "\u{E711}";
    pub const CHEVRON_LEFT: &str = "\u{E76B}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const MORE: &str = "\u{E712}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const CHROME_CLOSE: &str = "\u{E8BB}";
}

#[derive(Resource)]
pub struct UiFonts {
    /// Bahnschrift, a variable font.
    pub display: Handle<Font>,
    pub mono: Handle<Font>,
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
            display: load("bahnschrift.ttf"),
            mono: load("consola.ttf"),
            icons: load("segmdl2.ttf"),
        }
    }
}

/// The visibility of something shown or hidden.
pub fn shown(on: bool) -> Visibility {
    if on {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

/// The display of something laid out or not.
pub fn display(on: bool) -> Display {
    if on { Display::Flex } else { Display::None }
}

/// Lays `node` out or not. Writes only a change: any write lays the UI out again.
pub fn show(mut node: Mut<Node>, on: bool) {
    let display = display(on);
    if node.display != display {
        node.display = display;
    }
}

/// Changes a text, if it differs: any write shapes it again.
pub fn set_text(mut text: Mut<Text>, value: &str) {
    if text.0 != value {
        text.0 = value.to_owned();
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

/// A line of Bahnschrift with `weight`, its letters `spacing` ems apart.
pub fn label(
    f: &UiFonts,
    content: impl Into<String>,
    size: f32,
    color: Color,
    weight: FontWeight,
    spacing: f32,
) -> impl Bundle {
    (
        Text::new(content),
        TextFont {
            font: FontSource::Handle(f.display.clone()),
            font_size: FontSize::Px(size),
            weight,
            ..default()
        },
        TextColor(color),
        LetterSpacing::Px(size * spacing),
        TextLayout::no_wrap(),
    )
}

/// A small heading in spaced capitals.
pub fn eyebrow(f: &UiFonts, content: &str) -> impl Bundle {
    label(
        f,
        content.to_uppercase(),
        12.0,
        FOAM,
        FontWeight::NORMAL,
        0.18,
    )
}

/// The "THPG FPV" wordmark.
pub fn wordmark(parent: &mut ChildSpawnerCommands, f: &UiFonts, size: f32) {
    parent
        .spawn(Node {
            column_gap: px(size * 0.4),
            ..default()
        })
        .with_children(|w| {
            w.spawn(label(f, "THPG", size, MILK, FontWeight::BOLD, 0.14));
            w.spawn(label(f, "FPV", size, ACCENT, FontWeight::BOLD, 0.14));
        });
}

/// A button's (or row's) background and border, normally and under the pointer.
#[derive(Component, Clone, Copy)]
pub struct Skin {
    pub bg: Color,
    pub hover: Color,
    pub border: Color,
    pub border_hover: Color,
}

impl Skin {
    pub const PRIMARY: Self = Self {
        bg: ACCENT,
        hover: ACCENT_HOVER,
        border: ACCENT,
        border_hover: ACCENT_HOVER,
    };
    pub const PLAIN: Self = Self {
        bg: ROAST,
        hover: BEAN,
        border: LINE_STRONG,
        border_hover: LATTE,
    };

    /// No border, and a background only under the pointer (or also normally).
    pub const fn flat(bg: Color, hover: Color) -> Self {
        Self {
            bg,
            hover,
            border: Color::NONE,
            border_hover: Color::NONE,
        }
    }

    pub fn primary(self) -> bool {
        self.bg == ACCENT
    }
}

/// Buttons light up under the pointer; disabled ones turn plain.
fn skin(
    mut nodes: Query<(
        &Skin,
        &Hovered,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
        Option<&mut BorderColor>,
    )>,
) {
    for (skin, hovered, disabled, mut bg, border) in &mut nodes {
        let (fill, edge) = match (disabled, hovered.0) {
            (true, _) => (
                if skin.bg == Color::NONE {
                    Color::NONE
                } else {
                    ROAST
                },
                if skin.border == Color::NONE {
                    Color::NONE
                } else {
                    LINE
                },
            ),
            (false, true) => (skin.hover, skin.border_hover),
            (false, false) => (skin.bg, skin.border),
        };
        bg.set_if_neq(BackgroundColor(fill));
        if let Some(mut border) = border {
            border.set_if_neq(BorderColor::all(edge));
        }
    }
}

/// A button `height` high with a centred row of children.
pub fn button(skin: Skin, height: f32, padding: f32) -> impl Bundle {
    custom_button(skin, button_node(height, padding))
}

/// A button's layout. Buttons are sharp.
pub fn button_node(height: f32, padding: f32) -> Node {
    Node {
        height: px(height),
        flex_shrink: 0.0,
        padding: UiRect::horizontal(px(padding)),
        column_gap: px(10.0),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        border: UiRect::all(px(1.0)),
        border_radius: BorderRadius::all(px(3.0)),
        ..default()
    }
}

/// A button with a layout based on [`button_node`].
pub fn custom_button(skin: Skin, node: Node) -> impl Bundle {
    (
        WButton,
        Hovered::default(),
        skin,
        node,
        BackgroundColor(skin.bg),
        BorderColor::all(skin.border),
    )
}

/// A button's caption in spaced capitals.
pub fn caption(f: &UiFonts, content: &str, size: f32, skin: Skin, spacing: f32) -> impl Bundle {
    let (color, weight) = if skin.primary() {
        (PANEL, FontWeight::SEMIBOLD)
    } else {
        (MILK, FontWeight::NORMAL)
    };
    label(f, content.to_uppercase(), size, color, weight, spacing)
}

/// A keycap. `on` is the accent button it sits on, if any; `radius` is small inside buttons.
pub fn keycap(
    parent: &mut ChildSpawnerCommands,
    f: &UiFonts,
    key: &str,
    on: Option<Skin>,
    radius: f32,
    marker: impl Bundle,
) {
    let primary = on.is_some_and(Skin::primary);
    let (bg, border, color) = if primary {
        (Color::NONE, PANEL, PANEL)
    } else {
        (ROAST, LINE_STRONG, MILK)
    };
    parent.spawn((
        Node {
            min_width: px(22.0),
            justify_content: JustifyContent::Center,
            padding: UiRect::axes(px(6.0), px(2.0)),
            border: UiRect::new(px(1.0), px(1.0), px(1.0), px(3.0)),
            border_radius: BorderRadius::all(px(radius)),
            ..default()
        },
        BackgroundColor(bg),
        BorderColor::all(border),
        children![(text(key, &f.mono, 12.0, color), marker)],
    ));
}

/// A row of blocks showing a fraction from 0 to 1, like an OSD battery gauge.
#[derive(Component, PartialEq)]
pub struct Gauge(pub f32);

pub fn gauge(parent: &mut ChildSpawnerCommands, blocks: usize, marker: impl Bundle) {
    parent
        .spawn((
            Gauge(0.0),
            marker,
            Node {
                height: px(8.0),
                flex_shrink: 0.0,
                column_gap: px(2.0),
                ..default()
            },
        ))
        .with_children(|g| {
            for _ in 0..blocks {
                g.spawn((
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0.0),
                        ..default()
                    },
                    BackgroundColor(LINE),
                ));
            }
        });
}

fn paint_gauges(
    gauges: Query<(&Gauge, &Children), Changed<Gauge>>,
    mut blocks: Query<&mut BackgroundColor>,
) {
    for (gauge, children) in &gauges {
        let lit = (gauge.0 * children.len() as f32).round() as usize;
        for (i, child) in children.iter().enumerate() {
            if let Ok(mut bg) = blocks.get_mut(child) {
                bg.set_if_neq(BackgroundColor(if i < lit { ACCENT } else { LINE }));
            }
        }
    }
}

/// The launcher, which doesn't add [`plugin`], runs these itself.
pub fn widget_plugin(app: &mut App) {
    app.add_systems(Update, (skin, paint_gauges, pointer_cursor));
}

/// Keeps the arrow over a button: window controls don't take the hand.
#[derive(Component)]
pub struct ArrowCursor;

/// A pointing hand over anything clickable, as in a browser.
fn pointer_cursor(
    mut commands: Commands,
    clickable: Query<
        (&Hovered, Has<InteractionDisabled>),
        (Or<(With<WButton>, With<Slider>)>, Without<ArrowCursor>),
    >,
    window: Single<(Entity, Option<&CursorIcon>), With<PrimaryWindow>>,
) {
    let over = clickable
        .iter()
        .any(|(hovered, disabled)| hovered.0 && !disabled);
    let icon = CursorIcon::System(if over {
        SystemCursorIcon::Pointer
    } else {
        SystemCursorIcon::Default
    });
    let (entity, current) = *window;
    if current != Some(&icon) {
        commands.entity(entity).insert(icon);
    }
}

/// A drop shadow under panels and popups.
pub fn shadow(y: f32, blur: f32) -> BoxShadow {
    BoxShadow::new(
        Color::srgba(0.0, 0.0, 0.0, 0.6),
        px(0.0),
        px(y),
        px(0.0),
        px(blur),
    )
}
