//! Escape pause menu: a panel with Display, Graphics, Audio, World and System tabs, a close button, and along the
//! bottom Drone settings, Free camera (Place drone while in it: what Space does) and Respawn (Quit is in System). While
//! it is open, game time is paused and the other key bindings are off (see [`controls_active`]). The drone's own
//! settings are in libfpv's overlay (F8).
//!
//! `settings` describes the settings and keeps them in `config.ini`; `controls` holds the widgets bound to them.

mod controls;
mod settings;

use bevy::{
    ecs::system::SystemParam,
    input::{
        InputSystems,
        mouse::{MouseScrollUnit, MouseWheel},
    },
    input_focus::{InputFocus, InputFocusSystems},
    picking::hover::Hovered,
    prelude::*,
    text::FontWeight,
    ui::InteractionDisabled,
    ui_widgets::{Activate, Button as WButton},
};

use self::{
    controls::{choice, slider, toggle},
    settings::{Setting, Settings},
};
use crate::fpv::drone::{CamMode, Launch};
use crate::ui::{
    ACCENT, BEAN, FOAM, LATTE, LINE, MILK, PANEL, ROAST, Skin, UiFonts, button, caption, eyebrow,
    icon, keycap, label, shadow, text, wordmark,
};

pub(crate) use settings::load_settings;

pub fn plugin(app: &mut App) {
    app.init_state::<MenuState>()
        .init_resource::<MenuTab>()
        .init_resource::<UiFonts>()
        .add_plugins(controls::plugin)
        .add_systems(
            Startup,
            (setup, load_settings, controls::disable_options.after(setup)),
        )
        .add_systems(Last, settings::save_settings.before(crate::fpv::terminate))
        .add_systems(
            PreUpdate,
            toggle_menu
                .after(InputSystems)
                .after(crate::fpv::forward_input)
                .before(InputFocusSystems::Dispatch)
                .run_if(not_typing),
        )
        .add_systems(
            OnEnter(MenuState::Open),
            (open, show_overlay_key, show_mode_buttons),
        )
        .add_systems(OnExit(MenuState::Open), close)
        .add_systems(
            Update,
            (show_tab, controls::sync, paint_tabs, scroll)
                .chain()
                .run_if(in_state(MenuState::Open)),
        )
        .add_observer(on_activate);
}

#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MenuState {
    #[default]
    Closed,
    Open,
}

/// Run condition for the app's key bindings: off while the menu is open, a report note or radius is typed
/// or libfpv's overlay has the input.
pub fn controls_active(
    menu: Res<State<MenuState>>,
    typing: Typing,
    overlay: Res<crate::fpv::OverlayInput>,
) -> bool {
    *menu.get() == MenuState::Closed && !typing.active() && crate::fpv::overlay_released(overlay)
}

/// Whether a report note or a water sound's radius is being typed. Both are dev tools.
#[derive(SystemParam)]
pub struct Typing<'w> {
    note: Res<'w, crate::inspect::Note>,
    radius: Res<'w, crate::inspect::RadiusEntry>,
}

impl Typing<'_> {
    pub fn active(&self) -> bool {
        self.note.typing() || self.radius.typing()
    }
}

/// Run condition: no report note is being typed.
pub fn not_typing(typing: Typing) -> bool {
    !typing.active()
}

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
enum MenuTab {
    #[default]
    Display,
    Graphics,
    Audio,
    World,
    System,
}

impl MenuTab {
    const ALL: [MenuTab; 5] = [
        MenuTab::Display,
        MenuTab::Graphics,
        MenuTab::Audio,
        MenuTab::World,
        MenuTab::System,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuTab::World => "WORLD",
            MenuTab::Audio => "AUDIO",
            MenuTab::Display => "DISPLAY",
            MenuTab::Graphics => "GRAPHICS",
            MenuTab::System => "SYSTEM",
        }
    }
}

#[derive(Component)]
struct MenuRoot;

#[derive(Component)]
struct TabButton(MenuTab);

#[derive(Component)]
struct Page(MenuTab);

/// A page's scrolling settings list.
#[derive(Component)]
struct PageBody;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Action {
    Resume,
    Quit,
    /// Closes the menu and opens libfpv's overlay.
    OpenOverlay,
    ResetSun,
    /// Closes the menu and does what Space does: the free camera from the drone, the drone placed from the free camera.
    ToggleCamera,
    /// Closes the menu and puts the drone back at its launch point.
    Respawn,
}

/// The keycap showing libfpv's overlay key (players can rebind it in the overlay).
#[derive(Component)]
struct OverlayKey;

fn setup(mut commands: Commands, f: Res<UiFonts>) {
    commands
        .spawn((
            MenuRoot,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.54)),
            GlobalZIndex(50),
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: px(820.0),
                    height: px(640.0),
                    max_height: percent(95.0),
                    flex_direction: FlexDirection::Column,
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(LINE),
                shadow(8.0, 32.0),
            ))
            .with_children(|panel| {
                header(panel, &f);
                tabs(panel, &f);
                page(panel, &f, MenuTab::World, world_page);
                page(panel, &f, MenuTab::Audio, audio_page);
                page(panel, &f, MenuTab::Display, display_page);
                page(panel, &f, MenuTab::Graphics, graphics_page);
                page(panel, &f, MenuTab::System, system_page);
                footer(panel, &f);
            });
        });
}

/// The wordmark, and the close button in the corner.
fn header(panel: &mut ChildSpawnerCommands, f: &UiFonts) {
    panel
        .spawn(Node {
            min_height: px(58.0),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            padding: UiRect::new(px(30.0), px(30.0), px(26.0), px(0.0)),
            ..default()
        })
        .with_children(|h| wordmark(h, f, 22.0));
    panel.spawn((
        WButton,
        Action::Resume,
        Hovered::default(),
        Skin::flat(Color::NONE, BEAN),
        Node {
            position_type: PositionType::Absolute,
            top: px(10.0),
            right: px(10.0),
            width: px(40.0),
            height: px(40.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border_radius: BorderRadius::all(px(3.0)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        children![text(icon::CLOSE, &f.icons, 16.0, LATTE)],
    ));
}

fn tabs(panel: &mut ChildSpawnerCommands, f: &UiFonts) {
    panel
        .spawn((
            Node {
                flex_shrink: 0.0,
                column_gap: px(4.0),
                margin: UiRect::new(px(30.0), px(30.0), px(14.0), px(0.0)),
                border: UiRect::bottom(px(1.0)),
                ..default()
            },
            BorderColor::all(LINE),
        ))
        .with_children(|bar| {
            for tab in MenuTab::ALL {
                bar.spawn((
                    WButton,
                    TabButton(tab),
                    Hovered::default(),
                    Node {
                        flex_grow: 1.0,
                        flex_basis: px(0.0),
                        height: px(38.0),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        border: UiRect::bottom(px(3.0)),
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                    BorderColor::all(Color::NONE),
                    children![label(f, tab.label(), 13.0, FOAM, FontWeight::NORMAL, 0.14)],
                ));
            }
        });
}

fn footer(panel: &mut ChildSpawnerCommands, f: &UiFonts) {
    panel
        .spawn((
            Node {
                flex_shrink: 0.0,
                column_gap: px(8.0),
                padding: UiRect::axes(px(30.0), px(26.0)),
                border: UiRect::top(px(1.0)),
                ..default()
            },
            BorderColor::all(LINE),
        ))
        .with_children(|bar| {
            let skin = Skin::PRIMARY;
            footer_button(
                bar,
                f,
                Action::OpenOverlay,
                "Drone settings",
                "F8",
                skin,
                OverlayKey,
            );
            let skin = Skin::PLAIN;
            footer_button(
                bar,
                f,
                Action::ToggleCamera,
                "Free camera",
                "Space",
                skin,
                (),
            );
            footer_button(bar, f, Action::Respawn, "Respawn", "R", Skin::PLAIN, ());
        });
}

/// One of the footer's buttons, which share its width equally.
fn footer_button(
    bar: &mut ChildSpawnerCommands,
    f: &UiFonts,
    action: Action,
    name: &str,
    key: &str,
    skin: Skin,
    marker: impl Bundle,
) {
    bar.spawn((action, button(skin, 36.0, 16.0)))
        .insert(Node {
            height: px(36.0),
            flex_grow: 1.0,
            flex_basis: px(0.0),
            column_gap: px(10.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            border: UiRect::all(px(1.0)),
            border_radius: BorderRadius::all(px(3.0)),
            ..default()
        })
        .with_children(|b| {
            b.spawn(caption(f, name, 13.0, skin, 0.12));
            keycap(b, f, key, Some(skin), 3.0, marker);
        });
}

fn world_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    section(p, f, "Sun", Some((Action::ResetSun, "Reset")));
    slider(p, f, Setting::SunAzimuth, "Azimuth");
    slider(p, f, Setting::SunElevation, "Elevation");
    section(p, f, "Geometry", None);
    toggle(p, f, Setting::WireCollision, "Wire collision");
    section(p, f, "Portals", None);
    toggle(
        p,
        f,
        Setting::FreeCameraTeleports,
        "Free camera can teleport",
    );
}

fn audio_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    section(p, f, "Volume", None);
    slider(p, f, Setting::Volume, "Overall");
    slider(p, f, Setting::DroneVolume, "Drone");
    slider(p, f, Setting::EnvironmentVolume, "Environment");
}

fn display_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    section(p, f, "Window", None);
    choice(p, f, Setting::WindowMode, "Window mode");
    toggle(p, f, Setting::Vsync, "VSync");
    choice(p, f, Setting::FpsCap, "Frame rate cap");
    section(p, f, "Image", None);
    choice(p, f, Setting::VideoEffect, "Video effect");
    slider(p, f, Setting::Exposure, "Exposure");
    slider(p, f, Setting::MinExposure, "Darkness exposure");
    slider(p, f, Setting::MotionBlur, "Motion blur");
}

fn graphics_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    section(p, f, "Anti-aliasing", None);
    choice(p, f, Setting::AntiAliasing, "Method");
    p.spawn((
        controls::DlssRows,
        Node {
            display: Display::None,
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            ..default()
        },
    ))
    .with_children(|group| {
        choice(group, f, Setting::DlssMode, "DLSS mode");
        slider(group, f, Setting::DlssSharpness, "DLSS sharpness");
    });
    section(p, f, "Quality", None);
    choice(p, f, Setting::GiRays, "Global illumination");
    choice(p, f, Setting::ShadowCascades, "Shadows");
    choice(p, f, Setting::Water, "Water");
    choice(p, f, Setting::Anisotropy, "Anisotropic filtering");
}

fn system_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    section(p, f, "HUD", None);
    toggle(p, f, Setting::ShowFps, "Show FPS");
    toggle(p, f, Setting::ShowBake, "Show GI status");
    section(p, f, "Game", None);
    row(p, f, "Quit to desktop", |c| {
        let skin = Skin::PLAIN;
        // as wide as the switches above
        c.spawn((Action::Quit, button(skin, 30.0, 0.0)))
            .insert(Node {
                width: px(140.0),
                height: px(30.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(3.0)),
                ..default()
            })
            .with_children(|b| {
                b.spawn(caption(f, "Quit", 12.0, skin, 0.12));
            });
    });
}

/// A heading with a line after it, and maybe a small button at the end.
fn section(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    title: &str,
    action: Option<(Action, &str)>,
) {
    page.spawn(Node {
        height: px(40.0),
        flex_shrink: 0.0,
        margin: UiRect::top(px(8.0)),
        align_items: AlignItems::Center,
        column_gap: px(12.0),
        ..default()
    })
    .with_children(|s| {
        s.spawn(eyebrow(f, title));
        s.spawn((
            Node {
                flex_grow: 1.0,
                height: px(1.0),
                ..default()
            },
            BackgroundColor(LINE),
        ));
        if let Some((action, name)) = action {
            let skin = Skin::PLAIN;
            s.spawn((action, button(skin, 24.0, 10.0)))
                .with_children(|b| {
                    b.spawn(caption(f, name, 11.0, skin, 0.12));
                });
        }
    });
}

/// A setting, lit under the pointer: its name on the left, its control on the right.
fn row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    name: &str,
    control: impl FnOnce(&mut ChildSpawnerCommands),
) {
    page.spawn((
        Hovered::default(),
        Skin::flat(Color::NONE, ROAST),
        Node {
            height: px(42.0),
            flex_shrink: 0.0,
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            column_gap: px(16.0),
            padding: UiRect::horizontal(px(10.0)),
            margin: UiRect::horizontal(px(-10.0)),
            border_radius: BorderRadius::all(px(10.0)),
            ..default()
        },
        BackgroundColor(Color::NONE),
    ))
    .with_children(|r| {
        r.spawn(label(f, name, 15.0, MILK, FontWeight::SEMIBOLD, 0.0));
        r.spawn(Node {
            width: px(420.0),
            flex_shrink: 0.0,
            justify_content: JustifyContent::FlexEnd,
            align_items: AlignItems::Center,
            column_gap: px(14.0),
            ..default()
        })
        .with_children(control);
    });
}

/// A tab's content.
fn page(
    panel: &mut ChildSpawnerCommands,
    f: &UiFonts,
    tab: MenuTab,
    build: fn(&mut ChildSpawnerCommands, &UiFonts),
) {
    // the settings scroll (mouse wheel) when they don't fit
    panel
        .spawn((
            Page(tab),
            PageBody,
            Node {
                flex_grow: 1.0,
                flex_basis: px(0.0),
                min_height: px(0.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::new(px(30.0), px(22.0), px(4.0), px(12.0)),
                margin: UiRect::right(px(8.0)),
                overflow: Overflow::scroll_y(),
                ..default()
            },
        ))
        .with_children(|body| build(body, f));
}

fn show_overlay_key(mut labels: Query<&mut Text, With<OverlayKey>>) {
    let key = crate::fpv::overlay_key_name();
    for mut text in &mut labels {
        text.0 = key.to_string();
    }
}

/// The Space button says what it will do. It and Respawn are disabled in spawn selection.
fn show_mode_buttons(
    mode: Res<State<CamMode>>,
    mut commands: Commands,
    buttons: Query<(Entity, &Action, &Children)>,
    parts: Query<&Children>,
    mut texts: Query<(&mut Text, &mut TextColor)>,
) {
    let disabled = *mode.get() == CamMode::Spawn;
    let color = if disabled { FOAM } else { MILK };
    for (entity, action, children) in &buttons {
        if !matches!(action, Action::ToggleCamera | Action::Respawn) {
            continue;
        }
        if disabled {
            commands.entity(entity).insert(InteractionDisabled);
        } else {
            commands.entity(entity).remove::<InteractionDisabled>();
        }
        for &child in children {
            // the caption, else the keycap with its text inside
            if let Ok((mut text, mut text_color)) = texts.get_mut(child) {
                if matches!(action, Action::ToggleCamera) {
                    text.0 = if *mode.get() == CamMode::Free {
                        "PLACE DRONE".into()
                    } else {
                        "FREE CAMERA".into()
                    };
                }
                text_color.0 = color;
            } else if let Ok(key) = parts.get(child) {
                for &child in key {
                    if let Ok((_, mut text_color)) = texts.get_mut(child) {
                        text_color.0 = color;
                    }
                }
            }
        }
    }
}

/// Not while libfpv's overlay is open: Esc closes that.
fn toggle_menu(
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<State<MenuState>>,
    overlay: Res<crate::fpv::OverlayInput>,
    mut next: ResMut<NextState<MenuState>>,
) {
    if keys.just_pressed(KeyCode::Escape) && !overlay.open && !overlay.wants_input {
        next.set(match state.get() {
            MenuState::Closed => MenuState::Open,
            MenuState::Open => MenuState::Closed,
        });
    }
}

/// The camera controller is released by `camera::pause_camera`, which also watches the menu.
fn open(mut time: ResMut<Time<Virtual>>, mut root: Single<&mut Node, With<MenuRoot>>) {
    time.pause();
    root.display = Display::Flex;
}

fn close(
    mut time: ResMut<Time<Virtual>>,
    mut root: Single<&mut Node, With<MenuRoot>>,
    focus: Option<ResMut<InputFocus>>,
) {
    time.unpause();
    root.display = Display::None;
    // a focused toggle or button would also act on Space, which switches to the drone
    if let Some(mut focus) = focus {
        focus.clear();
    }
}

fn on_activate(
    activate: On<Activate>,
    actions: Query<&Action>,
    tabs: Query<&TabButton>,
    mut tab: ResMut<MenuTab>,
    mut next: ResMut<NextState<MenuState>>,
    mode: Res<State<CamMode>>,
    mut camera: ResMut<NextState<CamMode>>,
    mut settings: Settings,
    mut launch: ResMut<Launch>,
    mut exit: MessageWriter<AppExit>,
) {
    if let Ok(t) = tabs.get(activate.entity) {
        tab.set_if_neq(t.0);
    }
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    match action {
        Action::Resume => next.set(MenuState::Closed),
        Action::Quit => {
            exit.write(AppExit::Success);
        }
        Action::OpenOverlay => {
            next.set(MenuState::Closed);
            if let Some(api) = crate::fpv::api() {
                unsafe { (api.overlay_set_open)(1) };
            }
        }
        Action::ResetSun => settings.reset_sun(),
        Action::ToggleCamera => {
            next.set(MenuState::Closed);
            // disabled in spawn selection
            camera.set_if_different(if *mode.get() == CamMode::Free {
                CamMode::Drone
            } else {
                CamMode::Free
            });
        }
        Action::Respawn => {
            next.set(MenuState::Closed);
            if launch.again() {
                camera.set_if_different(CamMode::Drone);
            }
        }
    }
}

/// Shows the open tab's page.
fn show_tab(tab: Res<MenuTab>, mut pages: Query<(&Page, &mut Node)>) {
    for (page, mut node) in &mut pages {
        let display = if page.0 == *tab {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}

/// The open tab is underlined; the others light up under the pointer.
fn paint_tabs(
    tab: Res<MenuTab>,
    mut tabs: Query<(
        &TabButton,
        &Hovered,
        &Children,
        &mut BackgroundColor,
        &mut BorderColor,
    )>,
    mut captions: Query<&mut TextColor>,
) {
    for (button, hovered, children, mut bg, mut border) in &mut tabs {
        let open = button.0 == *tab;
        bg.set_if_neq(BackgroundColor(if hovered.0 { ROAST } else { Color::NONE }));
        border.set_if_neq(BorderColor::all(if open { ACCENT } else { Color::NONE }));
        for &child in children {
            if let Ok(mut color) = captions.get_mut(child) {
                color.set_if_neq(TextColor(if open || hovered.0 { MILK } else { FOAM }));
            }
        }
    }
}

/// Scrolls the open page's settings.
fn scroll(
    mut wheel: MessageReader<MouseWheel>,
    mut bodies: Query<(&mut ScrollPosition, &ComputedNode), With<PageBody>>,
) {
    let dy: f32 = wheel
        .read()
        .map(|w| match w.unit {
            MouseScrollUnit::Line => w.y * 40.0,
            MouseScrollUnit::Pixel => w.y,
        })
        .sum();
    if dy == 0.0 {
        return;
    }
    for (mut position, node) in &mut bodies {
        let max = ((node.content_size.y - node.size.y) * node.inverse_scale_factor).max(0.0);
        position.y = (position.y - dy).clamp(0.0, max);
    }
}
