//! Escape pause menu: a panel with General, Audio, Display, Graphics and Controls tabs, a close button, and along the
//! bottom Drone settings, Respawn, Spawn points and Quit. While it is open, game time is paused and the other key bindings are
//! off (see [`controls_active`]). The drone's own settings are in libfpv's overlay (F8).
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
        .add_systems(OnEnter(MenuState::Open), (open, show_overlay_key))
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

/// Whether a report note or a water sound's radius is being typed. Both are dev tools; otherwise always false.
#[derive(SystemParam)]
pub struct Typing<'w> {
    #[cfg(feature = "dev")]
    note: Res<'w, crate::inspect::Note>,
    #[cfg(feature = "dev")]
    radius: Res<'w, crate::inspect::RadiusEntry>,
    #[cfg(not(feature = "dev"))]
    _none: std::marker::PhantomData<&'w ()>,
}

impl Typing<'_> {
    pub fn active(&self) -> bool {
        #[cfg(feature = "dev")]
        {
            self.note.typing() || self.radius.typing()
        }
        #[cfg(not(feature = "dev"))]
        {
            false
        }
    }
}

/// Run condition: no report note is being typed.
pub fn not_typing(typing: Typing) -> bool {
    !typing.active()
}

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
enum MenuTab {
    #[default]
    General,
    Audio,
    Display,
    Graphics,
    Controls,
}

impl MenuTab {
    const ALL: [MenuTab; 5] = [
        MenuTab::General,
        MenuTab::Audio,
        MenuTab::Display,
        MenuTab::Graphics,
        MenuTab::Controls,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuTab::General => "GENERAL",
            MenuTab::Audio => "AUDIO",
            MenuTab::Display => "DISPLAY",
            MenuTab::Graphics => "GRAPHICS",
            MenuTab::Controls => "CONTROLS",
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
    /// Closes the menu and puts the drone back at its launch point.
    Respawn,
    /// Closes the menu and goes to spawn selection.
    ChooseSpawn,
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
                    height: px(612.0),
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
                page(panel, &f, MenuTab::General, general_page);
                page(panel, &f, MenuTab::Audio, audio_page);
                page(panel, &f, MenuTab::Display, display_page);
                page(panel, &f, MenuTab::Graphics, graphics_page);
                page(panel, &f, MenuTab::Controls, controls_page);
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
                padding: UiRect::new(px(30.0), px(30.0), px(14.0), px(26.0)),
                border: UiRect::top(px(1.0)),
                ..default()
            },
            BorderColor::all(LINE),
        ))
        .with_children(|bar| {
            let skin = Skin::PRIMARY;
            bar.spawn((Action::OpenOverlay, button(skin, 36.0, 16.0)))
                .with_children(|b| {
                    b.spawn(caption(f, "Drone settings", 13.0, skin, 0.12));
                    keycap(b, f, "F8", Some(skin), 3.0, OverlayKey);
                });
            let skin = Skin::PLAIN;
            bar.spawn((Action::Respawn, button(skin, 36.0, 16.0)))
                .with_children(|b| {
                    b.spawn(caption(f, "Respawn", 13.0, skin, 0.12));
                    keycap(b, f, "R", Some(skin), 3.0, ());
                });
            bar.spawn((Action::ChooseSpawn, button(skin, 36.0, 16.0)))
                .with_children(|b| {
                    b.spawn(caption(f, "Spawn points", 13.0, skin, 0.12));
                    keycap(b, f, "M", Some(skin), 3.0, ());
                });
            bar.spawn(Node {
                flex_grow: 1.0,
                ..default()
            });
            bar.spawn((Action::Quit, button(skin, 36.0, 16.0)))
                .with_children(|b| {
                    b.spawn(caption(f, "Quit", 13.0, skin, 0.12));
                });
        });
}

fn general_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    section(p, f, "Drone", None);
    toggle(p, f, Setting::WireCollision, "Wire collision");
    section(p, f, "Sun", Some((Action::ResetSun, "Reset")));
    slider(p, f, Setting::SunAzimuth, "Azimuth");
    slider(p, f, Setting::SunElevation, "Elevation");
    section(p, f, "HUD", None);
    toggle(p, f, Setting::ShowFps, "Show FPS");
    toggle(p, f, Setting::ShowBake, "Lighting bake progress");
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

/// The key bindings, the drone's and the free camera's side by side.
fn controls_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    let drone: &[(&str, &[&str])] = &[
        ("Free camera", &["Space"]),
        ("Respawn", &["R"]),
        ("Spawn points", &["M"]),
    ];
    let free: &[(&str, &[&str])] = &[
        ("Fly", &["W", "A", "S", "D"]),
        ("Down / up", &["Q", "E"]),
        ("Speed up", &["Shift"]),
        ("Speed up / slow down", &["Mouse wheel"]),
    ];
    p.spawn(Node {
        flex_shrink: 0.0,
        column_gap: px(48.0),
        ..default()
    })
    .with_children(|columns| {
        for (title, bindings) in [("Drone", drone), ("Free camera", free)] {
            columns
                .spawn(Node {
                    flex_grow: 1.0,
                    flex_basis: px(0.0),
                    flex_direction: FlexDirection::Column,
                    ..default()
                })
                .with_children(|column| {
                    section(column, f, title, None);
                    for &(name, keys) in bindings {
                        setting_row(column, f, name, Val::Auto, 4.0, |c| {
                            for key in keys {
                                keycap(c, f, key, None, 6.0, ());
                            }
                        });
                    }
                });
        }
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

/// A setting: its name on the left, its control on the right.
fn row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    name: &str,
    control: impl FnOnce(&mut ChildSpawnerCommands),
) {
    setting_row(page, f, name, px(420.0), 14.0, control);
}

/// A row lit under the pointer, `control` in a box `width` wide with `gap` between its parts.
fn setting_row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    name: &str,
    width: Val,
    gap: f32,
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
            width,
            flex_shrink: 0.0,
            justify_content: JustifyContent::FlexEnd,
            align_items: AlignItems::Center,
            column_gap: px(gap),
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
        Action::Respawn => {
            next.set(MenuState::Closed);
            if launch.again() {
                camera.set_if_different(CamMode::Drone);
            }
        }
        Action::ChooseSpawn => {
            next.set(MenuState::Closed);
            camera.set(CamMode::Spawn);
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
