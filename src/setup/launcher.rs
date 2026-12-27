//! The launcher, what the exe shows unless started with `--play`: the game folder, the state of the map and
//! libfpv, and one button: Build (whichever of the two isn't ready, from scratch, `setup`) until both are, then Play. It is a
//! small app of its own in the pause menu's style (`ui`). The checks are re-read every second and again on Play,
//! so files removed meanwhile bring back Build with a message; otherwise Play starts the exe again with `--play`
//! and closes. The window has no system title bar: a strip of our own drags it and holds minimise and close, and
//! DWM rounds its corners (Windows 11). The ... button opens a list above it: Create desktop shortcut puts a
//! `--play` shortcut to this exe on the desktop, Uninstall deletes the map and libfpv (`setup::uninstall`).

use std::{
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use bevy::{
    picking::hover::Hovered,
    prelude::*,
    time::common_conditions::on_timer,
    ui::InteractionDisabled,
    ui_widgets::{Activate, Button as WButton},
    window::{PresentMode, PrimaryWindow, RawHandleWrapper},
    winit::{UpdateMode, WinitSettings},
};

use crate::{
    setup::{self, MapState},
    ui::{
        ACCENT, ACCENT_HOVER, BUTTON_BORDER, BUTTON_HOVER, CLOSE_HOVER, CONTROL, DIVIDER, GOOD,
        HoverBg, MUTED, PANEL, PANEL_BORDER, SELECTED, TEXT, UiFonts, WARN, heading, icon,
        progress_bar, row, text,
    },
};

const TITLE_BAR: f32 = 32.0;

pub fn run() {
    App::new()
        // The launcher has no 3D view and needs neither NGX nor its Vulkan extensions.
        .add_plugins(
            DefaultPlugins
                .build()
                .disable::<bevy::anti_alias::dlss::DlssInitPlugin>()
                .disable::<bevy::anti_alias::AntiAliasPlugin>()
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "THPG FPV".into(),
                        resolution: (640, 480).into(),
                        resizable: false,
                        decorations: false,
                        // v-sync waits stall Windows' move loop: dragging the window stutters
                        present_mode: PresentMode::AutoNoVsync,
                        ..default()
                    }),
                    ..default()
                }),
        )
        .add_plugins(crate::ui::window_icon::plugin)
        .insert_resource(ClearColor(PANEL))
        // about 60 frames a second, sooner on input, so the launcher doesn't spin without v-sync
        .insert_resource(WinitSettings {
            focused_mode: UpdateMode::reactive(Duration::from_secs_f32(1.0 / 60.0)),
            unfocused_mode: UpdateMode::reactive_low_power(Duration::from_secs_f32(1.0 / 10.0)),
        })
        .insert_resource(Launcher::new())
        .init_resource::<UiFonts>()
        .add_systems(Startup, setup_ui)
        .add_systems(
            Update,
            (
                (
                    recheck.run_if(on_timer(Duration::from_secs(1))),
                    poll,
                    (show_items, show_hint, show_message, show_buttons),
                    hover,
                )
                    .chain(),
                chrome_hover,
                close_more,
                more_items,
                round_corners,
            ),
        )
        .add_observer(on_activate)
        .add_observer(on_chrome)
        .add_observer(on_more)
        .run();
}

/// Work done on other threads: the folder dialog, setup, uninstalling and the desktop shortcut.
#[derive(Default)]
struct Shared {
    picked: Option<PathBuf>,
    picking: bool,
    job: Option<Job>,
    /// The shortcut's outcome, once made.
    shortcut: Option<Result<(), String>>,
}

/// Setup's or uninstalling's progress.
struct Job {
    fraction: f32,
    line: String,
    /// `Some` when finished.
    result: Option<Result<(), String>>,
    /// The message on success.
    done: &'static str,
}

#[derive(Resource)]
struct Launcher {
    shared: Arc<Mutex<Shared>>,
    game: Option<PathBuf>,
    map: MapState,
    libfpv: Option<String>,
    /// Whether there's anything to uninstall.
    installed: bool,
    /// Setup's progress while it runs.
    fraction: Option<f32>,
    /// Setup's progress or outcome, shown above the buttons.
    message: Option<(String, Color)>,
    busy: bool,
}

impl Launcher {
    fn new() -> Self {
        Self {
            shared: default(),
            game: setup::remembered_game(),
            map: setup::map_state(),
            libfpv: setup::libfpv_version(),
            installed: setup::installed(),
            fraction: None,
            message: None,
            busy: false,
        }
    }

    fn ready(&self) -> bool {
        self.map == MapState::Ready && self.libfpv_ready()
    }

    fn libfpv_ready(&self) -> bool {
        self.libfpv.as_deref().is_some_and(setup::libfpv_accepted)
    }

    /// Re-reads the map and libfpv from disk.
    fn recheck(&mut self) {
        self.map = setup::map_state();
        self.libfpv = setup::libfpv_version();
        self.installed = setup::installed();
    }

    /// Only converting the map needs the game folder.
    fn can_build(&self) -> bool {
        self.map == MapState::Ready || self.game_valid()
    }

    fn game_valid(&self) -> bool {
        self.game
            .as_deref()
            .is_some_and(|g| crate::convert::find_data_dir(g).is_some())
    }

    fn ok(&self, item: Item) -> bool {
        match item {
            Item::Game => self.game_valid(),
            Item::Map => self.map == MapState::Ready,
            Item::Libfpv => self.libfpv_ready(),
        }
    }

    fn describe(&self, item: Item) -> String {
        match item {
            Item::Game => match &self.game {
                Some(g) => g.display().to_string(),
                None => "Not selected".into(),
            },
            Item::Map => match self.map {
                MapState::Ready => "Converted",
                MapState::Outdated => "Outdated, build again",
                MapState::Missing => "Not built",
            }
            .into(),
            Item::Libfpv => match &self.libfpv {
                None => "Not installed".into(),
                Some(v) if v != setup::LIBFPV_VERSION => {
                    format!("{v}, needs {}", setup::LIBFPV_VERSION)
                }
                Some(v) => v.clone(),
            },
        }
    }

    /// What Play found missing.
    fn missing(&self) -> String {
        let mut parts = Vec::new();
        match self.map {
            MapState::Missing => parts.push("the map is missing"),
            MapState::Outdated => parts.push("the map is outdated"),
            MapState::Ready => {}
        }
        if self.libfpv.is_none() {
            parts.push("libfpv is missing");
        } else if !self.libfpv_ready() {
            parts.push("libfpv is the wrong version");
        }
        format!("Can't play: {}. Build again to repair it", parts.join(", "))
    }
}

/// What the launcher checks: each has a row with a description and a check mark or cross.
#[derive(Clone, Copy)]
enum Item {
    Game,
    Map,
    Libfpv,
}

#[derive(Component)]
struct ItemText(Item);

#[derive(Component)]
struct ItemStatus(Item);

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Action {
    Browse,
    Build,
    Play,
    /// Opens the [`MoreList`].
    More,
}

impl Action {
    /// Build and Play: filled with the accent colour.
    fn primary(self) -> bool {
        matches!(self, Action::Build | Action::Play)
    }
}

/// Why the game folder won't do.
#[derive(Component)]
struct GameHint;

/// Setup's progress or outcome, and its bar.
#[derive(Component)]
struct Progress;

#[derive(Component)]
struct ProgressText;

#[derive(Component)]
struct ProgressBar;

#[derive(Component)]
struct ProgressFill;

/// A button's caption, dimmed while the button is disabled.
#[derive(Component)]
struct Caption;

/// The ... button and its list; a click outside it closes the list.
#[derive(Component)]
struct MoreMenu;

/// Opens upwards from the ... button.
#[derive(Component)]
struct MoreList;

#[derive(Component, Clone, Copy)]
enum MoreItem {
    Shortcut,
    Uninstall,
}

/// The title bar's minimise and close buttons.
#[derive(Component, Clone, Copy, PartialEq)]
enum Chrome {
    Minimize,
    Close,
}

/// An item's description and status; the game folder's has Browse between them.
fn item(c: &mut ChildSpawnerCommands, f: &UiFonts, item: Item) {
    c.spawn((
        ItemText(item),
        Node {
            max_width: px(300.0),
            ..default()
        },
        text("", &f.regular, 13.0, MUTED),
    ));
    if let Item::Game = item {
        c.spawn(button(Action::Browse, f, "Browse"));
    }
    c.spawn((
        ItemStatus(item),
        Node {
            margin: UiRect::left(px(12.0)),
            ..default()
        },
        text(icon::CLOSE, &f.icons, 12.0, WARN),
    ));
}

fn button(action: Action, f: &UiFonts, caption: &str) -> impl Bundle {
    let (normal, hover, color) = if action.primary() {
        (ACCENT, ACCENT_HOVER, PANEL)
    } else {
        (CONTROL, BUTTON_HOVER, TEXT)
    };
    (
        WButton,
        action,
        Hovered::default(),
        HoverBg { normal, hover },
        Node {
            padding: UiRect::axes(px(18.0), px(7.0)),
            border: UiRect::all(px(1.0)),
            border_radius: BorderRadius::all(px(6.0)),
            ..default()
        },
        BackgroundColor(normal),
        BorderColor::all(if action.primary() {
            ACCENT
        } else {
            BUTTON_BORDER
        }),
        children![(Caption, text(caption, &f.regular, 14.0, color))],
    )
}

/// The ... button with its list above it.
fn more_menu(c: &mut ChildSpawnerCommands, f: &UiFonts) {
    c.spawn((MoreMenu, Hovered::default(), Node::default()))
        .with_children(|m| {
            m.spawn((
                WButton,
                Action::More,
                Hovered::default(),
                HoverBg {
                    normal: CONTROL,
                    hover: BUTTON_HOVER,
                },
                Node {
                    padding: UiRect::axes(px(12.0), px(7.0)),
                    align_items: AlignItems::Center,
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(CONTROL),
                BorderColor::all(BUTTON_BORDER),
                children![(Caption, text(icon::MORE, &f.icons, 16.0, TEXT))],
            ));
            m.spawn((
                MoreList,
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    bottom: percent(100.0),
                    left: px(0.0),
                    margin: UiRect::bottom(px(4.0)),
                    min_width: px(200.0),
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
                for (item, caption, color) in [
                    (MoreItem::Uninstall, "Uninstall", WARN),
                    (MoreItem::Shortcut, "Create desktop shortcut", TEXT),
                ] {
                    list.spawn((
                        WButton,
                        item,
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
                        children![(Caption, text(caption, &f.regular, 13.0, color))],
                    ));
                }
            });
        });
}

fn chrome_button(chrome: Chrome, f: &UiFonts) -> impl Bundle {
    let glyph = match chrome {
        Chrome::Minimize => icon::MINIMIZE,
        Chrome::Close => icon::CHROME_CLOSE,
    };
    (
        WButton,
        chrome,
        Hovered::default(),
        Node {
            width: px(46.0),
            height: percent(100.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
        BackgroundColor(Color::NONE),
        children![(Caption, text(glyph, &f.icons, 10.0, MUTED))],
    )
}

fn grow() -> Node {
    Node {
        flex_grow: 1.0,
        ..default()
    }
}

fn setup_ui(mut commands: Commands, f: Res<UiFonts>) {
    commands.spawn(Camera2d);
    let root = commands
        .spawn(Node {
            width: percent(100.0),
            height: percent(100.0),
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .id();
    commands
        .spawn((
            ChildOf(root),
            Node {
                height: px(TITLE_BAR),
                flex_shrink: 0.0,
                ..default()
            },
        ))
        .with_children(|bar| {
            bar.spawn(grow()).observe(drag_window);
            bar.spawn(chrome_button(Chrome::Minimize, &f));
            bar.spawn(chrome_button(Chrome::Close, &f));
        });
    commands
        .spawn((
            ChildOf(root),
            Node {
                flex_grow: 1.0,
                flex_direction: FlexDirection::Column,
                padding: UiRect::new(px(32.0), px(32.0), px(0.0), px(24.0)),
                ..default()
            },
        ))
        .with_children(|page| {
            page.spawn(text("THPG FPV", &f.semibold, 26.0, TEXT));
            page.spawn(text(
                "FPV drone simulator set in the map of Tony Hawk's Proving Ground",
                &f.regular,
                13.0,
                MUTED,
            ));
            heading(page, &f, "Game");
            row(page, &f, "Game folder", |c| {
                item(c, &f, Item::Game);
            });
            page.spawn((GameHint, text("", &f.regular, 12.0, WARN)));
            heading(page, &f, "Components");
            row(page, &f, "Map", |c| item(c, &f, Item::Map));
            row(page, &f, "libfpv", |c| item(c, &f, Item::Libfpv));
            page.spawn(grow());
            page.spawn((
                Progress,
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(8.0),
                    padding: UiRect::bottom(px(14.0)),
                    ..default()
                },
                children![
                    (ProgressText, text("", &f.regular, 13.0, TEXT)),
                    (ProgressBar, progress_bar(Val::Auto, ProgressFill)),
                ],
            ));
            page.spawn((
                Node {
                    column_gap: px(10.0),
                    padding: UiRect::top(px(16.0)),
                    border: UiRect::top(px(1.0)),
                    ..default()
                },
                BorderColor::all(DIVIDER),
            ))
            .with_children(|b| {
                more_menu(b, &f);
                b.spawn(grow());
                b.spawn(button(Action::Build, &f, "Build"));
                b.spawn(button(Action::Play, &f, "Play"));
            });
        });
}

fn drag_window(press: On<PointerPress>, mut window: Single<&mut Window, With<PrimaryWindow>>) {
    if press.button == PointerButton::Primary {
        window.start_drag_move();
    }
}

fn on_chrome(
    activate: On<Activate>,
    chrome: Query<&Chrome>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
    mut exit: MessageWriter<AppExit>,
) {
    match chrome.get(activate.entity) {
        Ok(Chrome::Minimize) => window.set_minimized(true),
        Ok(Chrome::Close) => {
            exit.write(AppExit::Success);
        }
        Err(_) => {}
    }
}

fn chrome_hover(
    buttons: Query<(&Chrome, &Hovered, &Children, Entity), Changed<Hovered>>,
    mut bgs: Query<&mut BackgroundColor>,
    mut captions: Query<&mut TextColor, With<Caption>>,
) {
    for (chrome, hovered, children, entity) in &buttons {
        let (bg, color) = match (chrome, hovered.0) {
            (_, false) => (Color::NONE, MUTED),
            (Chrome::Minimize, true) => (BUTTON_HOVER, TEXT),
            (Chrome::Close, true) => (CLOSE_HOVER, Color::WHITE),
        };
        if let Ok(mut b) = bgs.get_mut(entity) {
            b.0 = bg;
        }
        for child in children {
            if let Ok(mut c) = captions.get_mut(*child) {
                c.0 = color;
            }
        }
    }
}

/// Asks DWM for Windows 11's rounded corners, which undecorated windows don't get by default.
fn round_corners(windows: Query<&RawHandleWrapper, Added<RawHandleWrapper>>) {
    for handle in &windows {
        #[cfg(windows)]
        if let raw_window_handle::RawWindowHandle::Win32(h) = handle.get_window_handle() {
            use windows_sys::Win32::Graphics::Dwm::{
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
            };
            let round = DWMWCP_ROUND;
            // Fails harmlessly before Windows 11.
            unsafe {
                DwmSetWindowAttribute(
                    h.hwnd.get(),
                    DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                    (&raw const round).cast(),
                    size_of_val(&round) as u32,
                );
            }
        }
        #[cfg(not(windows))]
        let _ = handle;
    }
}

fn on_activate(
    activate: On<Activate>,
    actions: Query<&Action>,
    mut launcher: ResMut<Launcher>,
    mut exit: MessageWriter<AppExit>,
) {
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    if launcher.busy {
        return;
    }
    match action {
        Action::Browse => browse(&launcher),
        Action::Build => {
            launcher.recheck();
            if launcher.can_build() {
                launcher.busy = true;
                launcher.message = None;
                let libfpv = !launcher.libfpv_ready();
                let game = launcher
                    .game
                    .clone()
                    .filter(|_| launcher.map != MapState::Ready);
                start_setup(launcher.shared.clone(), libfpv, game);
            }
        }
        Action::Play => {
            launcher.recheck();
            if !launcher.ready() {
                launcher.message = Some((launcher.missing(), WARN));
                return;
            }
            let started =
                std::env::current_exe().and_then(|exe| Command::new(exe).arg("--play").spawn());
            match started {
                Ok(_) => {
                    exit.write(AppExit::Success);
                }
                Err(e) => launcher.message = Some((format!("Couldn't start the game: {e}"), WARN)),
            }
        }
        Action::More => {}
    }
}

/// The ... button toggles its list; an item acts and closes it.
fn on_more(
    activate: On<Activate>,
    actions: Query<&Action>,
    items: Query<&MoreItem>,
    mut list: Single<&mut Node, With<MoreList>>,
    mut launcher: ResMut<Launcher>,
) {
    if actions.get(activate.entity) == Ok(&Action::More) {
        list.display = if list.display == Display::None {
            Display::Flex
        } else {
            Display::None
        };
        return;
    }
    let Ok(item) = items.get(activate.entity) else {
        return;
    };
    if launcher.busy {
        return;
    }
    match item {
        MoreItem::Shortcut => create_shortcut(launcher.shared.clone()),
        MoreItem::Uninstall => {
            if !launcher.installed {
                return;
            }
            launcher.busy = true;
            launcher.message = None;
            start_uninstall(launcher.shared.clone());
        }
    }
    list.display = Display::None;
}

/// Deletes the map and libfpv on another thread, with progress per file.
fn start_uninstall(shared: Arc<Mutex<Shared>>) {
    let job = |fraction, line: String| Job {
        fraction,
        line,
        result: None,
        done: "Uninstalled the map and libfpv. Build to set them up again",
    };
    shared.lock().unwrap().job = Some(job(0.0, "Uninstalling".into()));
    std::thread::spawn(move || {
        let result = setup::uninstall(&|done, total| {
            let f = done as f32 / total.max(1) as f32;
            shared.lock().unwrap().job =
                Some(job(f, format!("Uninstalling: {done} of {total} files")));
        })
        .map_err(|e| format!("Couldn't uninstall: {e}"));
        shared
            .lock()
            .unwrap()
            .job
            .get_or_insert(job(1.0, String::new()))
            .result = Some(result);
    });
}

/// Menu items light up under the pointer; Uninstall dims and stays plain when there's nothing to remove.
fn more_items(
    mut commands: Commands,
    launcher: Res<Launcher>,
    mut items: Query<(
        Entity,
        &MoreItem,
        &HoverBg,
        &Hovered,
        &Children,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
    )>,
    mut captions: Query<&mut TextColor, With<Caption>>,
) {
    for (entity, item, colors, hovered, children, disabled, mut bg) in &mut items {
        let enabled = !launcher.busy
            && match item {
                MoreItem::Uninstall => launcher.installed,
                MoreItem::Shortcut => true,
            };
        if enabled && disabled {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else if !enabled && !disabled {
            commands.entity(entity).insert(InteractionDisabled);
        }
        let color = if enabled && hovered.0 {
            colors.hover
        } else {
            colors.normal
        };
        bg.set_if_neq(BackgroundColor(color));
        let caption = match (enabled, item) {
            (false, _) => MUTED,
            (true, MoreItem::Uninstall) => WARN,
            (true, MoreItem::Shortcut) => TEXT,
        };
        for &child in children {
            if let Ok(mut c) = captions.get_mut(child) {
                c.set_if_neq(TextColor(caption));
            }
        }
    }
}

/// A click outside the ... menu closes its list.
fn close_more(
    mouse: Res<ButtonInput<MouseButton>>,
    menu: Single<&Hovered, With<MoreMenu>>,
    mut list: Single<&mut Node, With<MoreList>>,
) {
    if mouse.get_just_pressed().any(|_| true) && !menu.0 && list.display != Display::None {
        list.display = Display::None;
    }
}

/// Puts "THPG FPV.lnk" on the desktop: this exe with `--play`, its icon, started in its folder. Windows'
/// `WScript.Shell` makes it, through a hidden PowerShell; it also finds a desktop moved elsewhere (OneDrive).
fn create_shortcut(shared: Arc<Mutex<Shared>>) {
    std::thread::spawn(move || {
        let result = (|| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let dir = exe.parent().ok_or("no exe folder")?;
            const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
                $l = (New-Object -ComObject WScript.Shell).CreateShortcut(\
                (Join-Path ([Environment]::GetFolderPath('Desktop')) 'THPG FPV.lnk')); \
                $l.TargetPath = $env:THPG_SHORTCUT_EXE; $l.Arguments = '--play'; \
                $l.WorkingDirectory = $env:THPG_SHORTCUT_DIR; $l.IconLocation = $env:THPG_SHORTCUT_EXE + ',0'; \
                $l.Description = 'THPG FPV'; $l.Save()";
            let mut command = Command::new("powershell");
            command
                .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
                .env("THPG_SHORTCUT_EXE", &exe)
                .env("THPG_SHORTCUT_DIR", dir);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                command.creation_flags(CREATE_NO_WINDOW);
            }
            let out = command.output().map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
            }
        })();
        shared.lock().unwrap().shortcut = Some(result);
    });
}

fn browse(launcher: &Launcher) {
    let shared = launcher.shared.clone();
    {
        let mut s = shared.lock().unwrap();
        if s.picking {
            return;
        }
        s.picking = true;
    }
    let start = launcher.game.clone();
    std::thread::spawn(move || {
        let mut dialog =
            rfd::FileDialog::new().set_title("Tony Hawk's Proving Ground (PS3) game folder");
        if let Some(dir) = start.filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let picked = dialog.pick_folder();
        let mut s = shared.lock().unwrap();
        s.picking = false;
        s.picked = picked;
    });
}

/// Sets up what isn't ready, replacing what's there: libfpv if `libfpv` (first: quick, and it needs the network),
/// then the map if there's a `game` to convert it from.
fn start_setup(shared: Arc<Mutex<Shared>>, libfpv: bool, game: Option<PathBuf>) {
    const BUILT: &str = "Built. Ready to play";
    /// The part of the progress bar libfpv's download takes.
    const LIBFPV_SHARE: f32 = 0.15;
    let set = {
        let shared = shared.clone();
        move |fraction: f32, line: &str| {
            shared.lock().unwrap().job = Some(Job {
                fraction,
                line: line.to_owned(),
                result: None,
                done: BUILT,
            });
        }
    };
    let libfpv_share = if libfpv { LIBFPV_SHARE } else { 0.0 };
    let first = if libfpv {
        "Downloading libfpv"
    } else {
        "Converting the map"
    };
    set(0.0, first);
    std::thread::spawn(move || {
        let installed = if libfpv {
            setup::install_libfpv(&setup::pinned_libfpv(), &|line| set(0.02, line))
        } else {
            Ok(())
        };
        let result = installed.and_then(|()| {
            let Some(game) = game else {
                return Ok(());
            };
            set(libfpv_share, "Converting the map");
            setup::convert_map(&game, &|done, total, _| {
                let f = done as f32 / total.max(1) as f32;
                set(
                    libfpv_share + (1.0 - libfpv_share) * f,
                    &format!("Converting the map: {done} of {total} zones"),
                );
            })
        });
        let mut s = shared.lock().unwrap();
        let job = s.job.get_or_insert(Job {
            fraction: 1.0,
            line: String::new(),
            result: None,
            done: BUILT,
        });
        job.result = Some(result);
    });
}

fn recheck(mut launcher: ResMut<Launcher>) {
    if !launcher.busy {
        launcher.recheck();
    }
}

/// Takes in the other threads' results.
fn poll(mut launcher: ResMut<Launcher>) {
    let mut s = launcher.shared.lock().unwrap();
    let picked = s.picked.take();
    let shortcut = s.shortcut.take();
    let finished = s
        .job
        .as_mut()
        .and_then(|j| Some((j.result.take()?, j.done)));
    if finished.is_some() {
        s.job = None;
    }
    let progress = s.job.as_ref().map(|j| (j.fraction, j.line.clone()));
    drop(s);
    launcher.fraction = progress.as_ref().map(|&(fraction, _)| fraction);
    if let Some(result) = shortcut {
        launcher.message = Some(match result {
            Ok(()) => ("Desktop shortcut created".into(), TEXT),
            Err(e) => (format!("Couldn't create the shortcut: {e}"), WARN),
        });
    }
    if let Some(game) = picked {
        if crate::convert::find_data_dir(&game).is_some() {
            setup::remember_game(&game);
        }
        launcher.game = Some(game);
    }
    if let Some((result, done)) = finished {
        launcher.busy = false;
        launcher.recheck();
        launcher.message = Some(match result {
            Ok(()) => (done.into(), TEXT),
            Err(e) => (e, WARN),
        });
    } else if let Some((_, line)) = progress {
        launcher.message = Some((line, TEXT));
    }
}

fn show_items(
    launcher: Res<Launcher>,
    mut texts: Query<(&ItemText, &mut Text)>,
    mut statuses: Query<(&ItemStatus, &mut Text, &mut TextColor), Without<ItemText>>,
) {
    for (item, mut text) in &mut texts {
        text.0 = launcher.describe(item.0);
    }
    for (item, mut text, mut color) in &mut statuses {
        let (glyph, c) = if launcher.ok(item.0) {
            (icon::CHECK, GOOD)
        } else {
            (icon::CLOSE, WARN)
        };
        if text.0 != glyph {
            text.0 = glyph.into();
        }
        color.set_if_neq(TextColor(c));
    }
}

fn show_hint(launcher: Res<Launcher>, hint: Single<(&mut Text, &mut Node), With<GameHint>>) {
    let (mut text, mut node) = hint.into_inner();
    let message = match &launcher.game {
        _ if launcher.game_valid() => "",
        Some(_) => "Not a THPG game folder: no DATA folder with ZONES and PAK found in it",
        None => {
            "Pick your PS3 copy of Tony Hawk's Proving Ground (the folder holding PS3_GAME or USRDIR)"
        }
    };
    text.0 = message.into();
    node.display = if message.is_empty() {
        Display::None
    } else {
        Display::Flex
    };
}

fn show_message(
    launcher: Res<Launcher>,
    mut progress: Single<&mut Visibility, With<Progress>>,
    message: Single<(&mut Text, &mut TextColor), With<ProgressText>>,
    mut bar: Single<&mut Node, With<ProgressBar>>,
    mut fill: Single<&mut Node, (With<ProgressFill>, Without<ProgressBar>)>,
) {
    let (mut text, mut color) = message.into_inner();
    match &launcher.message {
        Some((m, c)) => {
            text.0 = m.clone();
            color.0 = *c;
            **progress = Visibility::Inherited;
        }
        None => **progress = Visibility::Hidden,
    }
    bar.display = if launcher.fraction.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    fill.width = percent(launcher.fraction.unwrap_or(0.0) * 100.0);
}

/// Build until everything is ready, then Play; captions dim on disabled buttons.
fn show_buttons(
    mut commands: Commands,
    launcher: Res<Launcher>,
    mut buttons: Query<(
        Entity,
        &Action,
        &Children,
        &mut Node,
        Has<InteractionDisabled>,
    )>,
    mut captions: Query<&mut TextColor, With<Caption>>,
) {
    let ready = launcher.ready();
    for (entity, &action, children, mut node, disabled) in &mut buttons {
        let shown = match action {
            Action::Build => !ready,
            Action::Play => ready,
            Action::Browse | Action::More => true,
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        let enabled = !launcher.busy
            && match action {
                Action::Build => launcher.can_build(),
                Action::Play => ready,
                Action::Browse | Action::More => true,
            };
        if enabled && disabled {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else if !enabled && !disabled {
            commands.entity(entity).insert(InteractionDisabled);
        }
        let color = match (enabled, action.primary()) {
            (false, _) => MUTED,
            (true, true) => PANEL,
            (true, false) => TEXT,
        };
        for &child in children {
            if let Ok(mut c) = captions.get_mut(child) {
                c.set_if_neq(TextColor(color));
            }
        }
    }
}

/// Buttons light up under the pointer; disabled ones stay plain.
fn hover(
    mut buttons: Query<(
        &Action,
        &HoverBg,
        &Hovered,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
        &mut BorderColor,
    )>,
) {
    for (action, colors, hovered, disabled, mut bg, mut border) in &mut buttons {
        let color = match (disabled, hovered.0) {
            (true, _) => CONTROL,
            (false, true) => colors.hover,
            (false, false) => colors.normal,
        };
        bg.set_if_neq(BackgroundColor(color));
        if action.primary() {
            border.set_if_neq(BorderColor::all(if disabled {
                BUTTON_BORDER
            } else {
                color
            }));
        }
    }
}
