//! Escape pause menu: a popup with General, Display, Graphics and Shortcuts tabs. While it is open, game time is paused and
//! the other key bindings are off (see [`controls_active`]). The drone's own settings are in libfpv's overlay (F8).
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
    ui_widgets::{Activate, Button as WButton},
};

use self::{
    controls::{dropdown, slider, toggle},
    settings::{Setting, Settings},
};
use crate::fpv::drone::CamMode;
use crate::ui::{
    BUTTON_BORDER, BUTTON_HOVER, CARD, CONTROL, DIVIDER, HoverBg, MUTED, PANEL, PANEL_BORDER,
    ROW_PAD, SELECTED, TEXT, UiFonts, heading, icon, row, text,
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
        .add_systems(OnExit(MenuState::Open), (close, controls::fold_dropdowns))
        .add_systems(
            Update,
            (
                controls::close_dropdowns,
                show_tab,
                controls::sync,
                hover,
                scroll,
            )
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
    Display,
    Graphics,
    Shortcuts,
}

impl MenuTab {
    const ALL: [MenuTab; 4] = [
        MenuTab::General,
        MenuTab::Display,
        MenuTab::Graphics,
        MenuTab::Shortcuts,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuTab::General => "General",
            MenuTab::Display => "Display",
            MenuTab::Graphics => "Graphics",
            MenuTab::Shortcuts => "Shortcuts",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            MenuTab::General => icon::SETTINGS,
            MenuTab::Display => icon::DISPLAY,
            MenuTab::Graphics => icon::GRAPHICS,
            MenuTab::Shortcuts => icon::KEYBOARD,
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
    /// Closes the menu and goes to spawn selection.
    ChooseSpawn,
}

/// Shows libfpv's overlay key (players can rebind it in the overlay) after the label.
#[derive(Component)]
struct OverlayKeyLabel(&'static str);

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
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.5)),
            GlobalZIndex(50),
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: px(860.0),
                    height: px(680.0),
                    max_height: percent(95.0),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_BORDER),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.6),
                    px(0.0),
                    px(8.0),
                    px(0.0),
                    px(32.0),
                ),
            ))
            .with_children(|panel| {
                sidebar(panel, &f);
                panel
                    .spawn(Node {
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Column,
                        ..default()
                    })
                    .with_children(|content| {
                        page(content, &f, MenuTab::General, general_page);
                        page(content, &f, MenuTab::Display, display_page);
                        page(content, &f, MenuTab::Graphics, graphics_page);
                        page(content, &f, MenuTab::Shortcuts, shortcuts_page);
                    });
            });
        });
}

fn general_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    heading(p, f, "Drone");
    button_row(p, f, Action::OpenOverlay, "Drone settings", "Open");
    button_row(p, f, Action::ChooseSpawn, "Spawn point", "Choose");
    toggle(p, f, Setting::WireCollision, "Wire collision");
    heading(p, f, "World");
    slider(p, f, Setting::SunAzimuth, "Sun azimuth");
    slider(p, f, Setting::SunElevation, "Sun elevation");
    button_row(p, f, Action::ResetSun, "Sun position", "Reset");
    heading(p, f, "Audio");
    slider(p, f, Setting::Volume, "Overall volume");
    slider(p, f, Setting::DroneVolume, "Drone volume");
    slider(p, f, Setting::EnvironmentVolume, "Environment volume");
    heading(p, f, "Other");
    toggle(p, f, Setting::ShowFps, "Show FPS");
    toggle(p, f, Setting::ShowBake, "Show lighting bake progress");
}

fn display_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    heading(p, f, "Window");
    dropdown(p, f, Setting::WindowMode, "Window mode");
    toggle(p, f, Setting::Vsync, "VSync");
    dropdown(p, f, Setting::FpsCap, "Frame rate cap");
    heading(p, f, "Image");
    dropdown(p, f, Setting::VideoEffect, "Video effect");
    slider(p, f, Setting::Exposure, "Exposure");
    slider(p, f, Setting::MinExposure, "Darkness exposure");
    slider(p, f, Setting::MotionBlur, "Motion blur");
}

fn graphics_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    heading(p, f, "Quality");
    dropdown(p, f, Setting::AntiAliasing, "Anti-aliasing");
    p.spawn((
        controls::DlssRows,
        Node {
            display: Display::None,
            flex_direction: FlexDirection::Column,
            ..default()
        },
    ))
    .with_children(|group| {
        dropdown(group, f, Setting::DlssMode, "DLSS mode");
        slider(group, f, Setting::DlssSharpness, "DLSS sharpness");
    });
    dropdown(p, f, Setting::GiRays, "Global illumination");
    dropdown(p, f, Setting::ShadowCascades, "Shadows");
    dropdown(p, f, Setting::Water, "Water");
    dropdown(p, f, Setting::Anisotropy, "Anisotropic filtering");
}

fn shortcuts_page(p: &mut ChildSpawnerCommands, f: &UiFonts) {
    heading(p, f, "Drone");
    shortcut(p, f, "Respawn", "R");
    shortcut(p, f, "Free camera toggle", "Space");
    shortcut(p, f, "Spawn selection", "M");
    shortcut(
        p,
        f,
        "Previous / next zone (spawn selection)",
        "Left / Right",
    );
    heading(p, f, "Free camera");
    shortcut(p, f, "Fly", "W A S D");
    shortcut(p, f, "Down / up", "Q / E");
    shortcut(p, f, "Faster", "Shift");
    shortcut(p, f, "Look around", "Mouse");
    shortcut(p, f, "Speed up / slow down", "Mouse wheel");
    #[cfg(feature = "dev")]
    {
        heading(p, f, "Debug");
        shortcut(p, f, "Report surface or view (free camera)", "R");
        shortcut(p, f, "Tagging mode (free camera)", "T");
        shortcut(p, f, "Rebuilt normals (free camera)", "V");
        shortcut(p, f, "Zone mode (free camera)", "Z");
        shortcut(p, f, "Portal editor (free camera)", "P");
        shortcut(p, f, "Light editor (free camera)", "L");
        shortcut(p, f, "Sound boxes (free camera)", "B");
        shortcut(p, f, "Water sounds (free camera)", "N");
        shortcut(p, f, "Spawn points (free camera)", "G");
    }
}

fn sidebar(panel: &mut ChildSpawnerCommands, f: &UiFonts) {
    panel
        .spawn((
            Node {
                width: px(220.0),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(10.0)),
                row_gap: px(2.0),
                border: UiRect::right(px(1.0)),
                ..default()
            },
            BorderColor::all(DIVIDER),
        ))
        .with_children(|side| {
            side.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(px(12.0), px(10.0)),
                    margin: UiRect::bottom(px(10.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(CARD),
                children![
                    text("THPG FPV", &f.semibold, 14.0, TEXT),
                    text("Paused", &f.regular, 12.0, MUTED),
                ],
            ));
            for tab in MenuTab::ALL {
                side.spawn((
                    WButton,
                    TabButton(tab),
                    Hovered::default(),
                    nav_item(f, tab.icon(), tab.label()),
                ));
            }
            side.spawn(Node {
                flex_grow: 1.0,
                ..default()
            });
            side.spawn((
                WButton,
                Action::Quit,
                Hovered::default(),
                HoverBg {
                    normal: Color::NONE,
                    hover: SELECTED,
                },
                nav_item(f, icon::QUIT, "Quit"),
            ));
        });
}

/// A sidebar entry: an icon and a label.
fn nav_item(f: &UiFonts, icon: &str, label: &str) -> impl Bundle {
    (
        Node {
            align_items: AlignItems::Center,
            column_gap: px(12.0),
            padding: UiRect::axes(px(12.0), px(8.0)),
            border_radius: BorderRadius::all(px(6.0)),
            ..default()
        },
        BackgroundColor(Color::NONE),
        children![
            text(icon, &f.icons, 14.0, TEXT),
            text(label, &f.regular, 14.0, TEXT),
        ],
    )
}

/// A tab's content: its title with the close button, then the rows `build` adds.
fn page(
    content: &mut ChildSpawnerCommands,
    f: &UiFonts,
    tab: MenuTab,
    build: fn(&mut ChildSpawnerCommands, &UiFonts),
) {
    content
        .spawn((
            Page(tab),
            Node {
                flex_grow: 1.0,
                min_height: px(0.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::new(px(28.0), px(20.0), px(18.0), px(18.0)),
                ..default()
            },
        ))
        .with_children(|page| {
            page.spawn((
                Node {
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    margin: UiRect::bottom(px(4.0)),
                    ..default()
                },
                children![
                    text(tab.label(), &f.semibold, 20.0, TEXT),
                    (
                        WButton,
                        Action::Resume,
                        Hovered::default(),
                        HoverBg {
                            normal: Color::NONE,
                            hover: SELECTED,
                        },
                        Node {
                            width: px(28.0),
                            height: px(28.0),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::all(px(6.0)),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                        children![text(icon::CLOSE, &f.icons, 12.0, TEXT)],
                    ),
                ],
            ));
            // the settings scroll (mouse wheel) when they don't fit
            page.spawn((
                PageBody,
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0.0),
                    min_height: px(0.0),
                    flex_direction: FlexDirection::Column,
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
            ))
            .with_children(|body| build(body, f));
        });
}

/// A label and a button doing `action`.
fn button_row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    action: Action,
    label: &'static str,
    caption: &str,
) {
    page.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        padding: UiRect::vertical(px(ROW_PAD)),
        ..default()
    })
    .with_children(|r| {
        let mut l = r.spawn(text(label, &f.semibold, 14.0, TEXT));
        if action == Action::OpenOverlay {
            l.insert(OverlayKeyLabel(label));
        }
        r.spawn((
            WButton,
            action,
            Hovered::default(),
            HoverBg {
                normal: CONTROL,
                hover: BUTTON_HOVER,
            },
            Node {
                padding: UiRect::axes(px(14.0), px(6.0)),
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(6.0)),
                ..default()
            },
            BackgroundColor(CONTROL),
            BorderColor::all(BUTTON_BORDER),
            children![text(caption, &f.regular, 13.0, TEXT)],
        ));
    });
}

/// A shortcut: its action on the left, its keys on the right.
fn shortcut(page: &mut ChildSpawnerCommands, f: &UiFonts, label: &str, keys: &str) {
    row(page, f, label, |c| {
        c.spawn((
            Node {
                padding: UiRect::axes(px(8.0), px(3.0)),
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(4.0)),
                ..default()
            },
            BackgroundColor(CONTROL),
            BorderColor::all(BUTTON_BORDER),
            children![text(keys, &f.regular, 13.0, TEXT)],
        ));
    });
}

fn show_overlay_key(mut labels: Query<(&OverlayKeyLabel, &mut Text)>) {
    let key = crate::fpv::overlay_key_name();
    for (label, mut text) in &mut labels {
        text.0 = format!("{} ({key})", label.0);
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

/// Tabs and buttons light up under the pointer; the open tab stays lit.
fn hover(
    tab: Res<MenuTab>,
    mut tabs: Query<(&TabButton, &Hovered, &mut BackgroundColor), Without<HoverBg>>,
    mut buttons: Query<(&HoverBg, &Hovered, &mut BackgroundColor)>,
) {
    for (button, hovered, mut bg) in &mut tabs {
        let lit = button.0 == *tab || hovered.0;
        bg.set_if_neq(BackgroundColor(if lit { SELECTED } else { Color::NONE }));
    }
    for (colors, hovered, mut bg) in &mut buttons {
        bg.set_if_neq(BackgroundColor(if hovered.0 {
            colors.hover
        } else {
            colors.normal
        }));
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
