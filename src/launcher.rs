//! The launcher, what the exe shows unless started with `--play`: the game folder, the state of the map and
//! libfpv, and one button: Build (both again from scratch, `setup`) until everything is ready, then Play. It is a
//! small app of its own in the pause menu's style. The checks are re-read every second and again on Play, so files
//! removed meanwhile bring back Build with a message; otherwise Play starts the exe again with `--play` and closes.
//! The window has no system title bar: a strip of our own drags it and holds minimise and close, and DWM rounds its
//! corners (Windows 11). Create desktop shortcut puts a `--play` shortcut to this exe on the desktop.

use std::{
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

use bevy::{
    picking::hover::Hovered,
    prelude::*,
    ui::InteractionDisabled,
    ui_widgets::{Activate, Button as WButton},
    window::{PresentMode, PrimaryWindow, RawHandleWrapper},
};

use crate::{
    menu::{
        ACCENT, BUTTON_BORDER, BUTTON_HOVER, CONTROL, DIVIDER, HEADING_GAP, HoverBg, MUTED, PANEL,
        TEXT, TRACK, UiFonts, row, text,
    },
    setup::{self, MapState},
};

const WARN: Color = Color::srgb_u8(0xe0, 0x6c, 0x6c);
const GOOD: Color = Color::srgb_u8(0x6e, 0xc0, 0x8a);
const ICON_CHECK: &str = "\u{E73E}";
const ICON_CROSS: &str = "\u{E711}";
const PRIMARY_HOVER: Color = Color::srgb_u8(0x9c, 0xc2, 0xde);
const ICON_MINIMIZE: &str = "\u{E921}";
const ICON_CHROME_CLOSE: &str = "\u{E8BB}";
const CLOSE_HOVER: Color = Color::srgb_u8(0xc4, 0x2b, 0x1c);
const TITLE_BAR: f32 = 32.0;

pub fn run() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "THPG FPV".into(),
                resolution: (640, 480).into(),
                resizable: false,
                decorations: false,
                present_mode: PresentMode::AutoVsync,
                ..default()
            }),
            ..default()
        }))
        .add_plugins(crate::icon::plugin)
        .insert_resource(ClearColor(PANEL))
        .insert_resource(Launcher::new())
        .add_systems(Startup, (setup_ui, check_latest))
        .add_systems(
            Update,
            ((poll, refresh, hover).chain(), chrome_hover, round_corners),
        )
        .add_observer(on_activate)
        .add_observer(on_chrome)
        .run();
}

/// Work done on other threads: the folder dialog, the release check, and setup.
#[derive(Default)]
struct Shared {
    picked: Option<PathBuf>,
    picking: bool,
    /// The latest libfpv version, once known (`None` inside when the check failed).
    latest: Option<Option<String>>,
    job: Option<Job>,
    /// The shortcut's outcome, once made.
    shortcut: Option<Result<(), String>>,
}

struct Job {
    fraction: f32,
    line: String,
    /// `Some` when finished.
    result: Option<Result<(), String>>,
}

#[derive(Resource)]
struct Launcher {
    shared: Arc<Mutex<Shared>>,
    game: Option<PathBuf>,
    map: MapState,
    libfpv: Option<String>,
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
            message: None,
            busy: false,
        }
    }

    fn ready(&self) -> bool {
        self.map == MapState::Ready && self.libfpv.is_some()
    }

    /// Re-reads the map and libfpv from disk.
    fn recheck(&mut self) {
        self.map = setup::map_state();
        self.libfpv = setup::libfpv_version();
    }

    fn game_valid(&self) -> bool {
        self.game
            .as_deref()
            .is_some_and(|g| crate::convert::find_data_dir(g).is_some())
    }
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Action {
    Browse,
    Build,
    Play,
    Shortcut,
}

#[derive(Component, Clone, Copy)]
enum Status {
    Game,
    Map,
    Libfpv,
}

#[derive(Component)]
struct GameText;

#[derive(Component)]
struct GameHint;

#[derive(Component)]
struct MapText;

#[derive(Component)]
struct LibfpvText;

#[derive(Component)]
struct Progress;

#[derive(Component)]
struct ProgressText;

#[derive(Component)]
struct ProgressBar;

#[derive(Component)]
struct ProgressFill;

fn status(s: Status, f: &UiFonts) -> impl Bundle {
    (
        s,
        Node {
            margin: UiRect::left(px(12.0)),
            ..default()
        },
        text(ICON_CROSS, &f.icons, 12.0, WARN),
    )
}

/// A button's caption, dimmed while the button is disabled.
#[derive(Component)]
struct Caption;

fn heading(page: &mut ChildSpawnerCommands, f: &UiFonts, label: &str) {
    page.spawn((
        Node {
            margin: UiRect::new(px(0.0), px(0.0), px(HEADING_GAP), px(4.0)),
            ..default()
        },
        children![text(label, &f.semibold, 13.0, MUTED)],
    ));
}

fn button(action: Action, f: &UiFonts, caption: &str, primary: bool) -> impl Bundle {
    let (normal, hover, color) = if primary {
        (ACCENT, PRIMARY_HOVER, PANEL)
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
        BorderColor::all(if primary { ACCENT } else { BUTTON_BORDER }),
        children![(Caption, text(caption, &f.regular, 14.0, color))],
    )
}

/// The title bar's minimise and close buttons.
#[derive(Component, Clone, Copy, PartialEq)]
enum Chrome {
    Minimize,
    Close,
}

fn chrome_button(chrome: Chrome, f: &UiFonts) -> impl Bundle {
    let icon = match chrome {
        Chrome::Minimize => ICON_MINIMIZE,
        Chrome::Close => ICON_CHROME_CLOSE,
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
        children![(Caption, text(icon, &f.icons, 10.0, MUTED))],
    )
}

fn setup_ui(mut commands: Commands, mut fonts: ResMut<Assets<Font>>) {
    let f = UiFonts::load(&mut fonts);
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
            bar.spawn(Node {
                flex_grow: 1.0,
                ..default()
            })
            .observe(drag_window);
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
                "FPV drone simulator over Tony Hawk's Proving Ground",
                &f.regular,
                13.0,
                MUTED,
            ));
            heading(page, &f, "Game");
            row(page, &f, "Game folder", |c| {
                c.spawn((
                    GameText,
                    Node {
                        max_width: px(300.0),
                        ..default()
                    },
                    text("", &f.regular, 13.0, MUTED),
                ));
                c.spawn(button(Action::Browse, &f, "Browse", false));
                c.spawn(status(Status::Game, &f));
            });
            page.spawn((GameHint, text("", &f.regular, 12.0, WARN)));
            heading(page, &f, "Setup");
            row(page, &f, "Map", |c| {
                c.spawn((MapText, text("", &f.regular, 13.0, MUTED)));
                c.spawn(status(Status::Map, &f));
            });
            row(page, &f, "libfpv", |c| {
                c.spawn((LibfpvText, text("", &f.regular, 13.0, MUTED)));
                c.spawn(status(Status::Libfpv, &f));
            });
            page.spawn(Node {
                flex_grow: 1.0,
                ..default()
            });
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
                    (
                        ProgressBar,
                        Node {
                            height: px(4.0),
                            border_radius: BorderRadius::all(px(2.0)),
                            ..default()
                        },
                        BackgroundColor(TRACK),
                        children![(
                            ProgressFill,
                            Node {
                                width: percent(0.0),
                                height: percent(100.0),
                                border_radius: BorderRadius::all(px(2.0)),
                                ..default()
                            },
                            BackgroundColor(ACCENT),
                        )],
                    ),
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
                b.spawn(button(
                    Action::Shortcut,
                    &f,
                    "Create desktop shortcut",
                    false,
                ));
                b.spawn(Node {
                    flex_grow: 1.0,
                    ..default()
                });
                b.spawn(button(Action::Build, &f, "Build", true));
                b.spawn(button(Action::Play, &f, "Play", true));
            });
        });
    commands.insert_resource(f);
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
            #[link(name = "dwmapi")]
            unsafe extern "system" {
                fn DwmSetWindowAttribute(
                    hwnd: isize,
                    attr: u32,
                    value: *const u32,
                    size: u32,
                ) -> i32;
            }
            const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
            const DWMWCP_ROUND: u32 = 2;
            // Fails harmlessly before Windows 11.
            unsafe {
                DwmSetWindowAttribute(
                    h.hwnd.get(),
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &DWMWCP_ROUND,
                    4,
                );
            }
        }
        #[cfg(not(windows))]
        let _ = handle;
    }
}

/// Looks up the latest libfpv release, to offer updates.
fn check_latest(launcher: Res<Launcher>) {
    let shared = launcher.shared.clone();
    std::thread::spawn(move || {
        let latest = setup::latest_libfpv().ok().map(|r| r.version);
        shared.lock().unwrap().latest = Some(latest);
    });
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
            if let Some(game) = launcher.game.clone().filter(|_| launcher.game_valid()) {
                launcher.busy = true;
                launcher.message = None;
                start_setup(launcher.shared.clone(), game);
            }
        }
        Action::Play => {
            launcher.recheck();
            if !launcher.ready() {
                launcher.message = Some((missing(&launcher), WARN));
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
        Action::Shortcut => create_shortcut(launcher.shared.clone()),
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

/// What Play found missing.
fn missing(launcher: &Launcher) -> String {
    let mut parts = Vec::new();
    match launcher.map {
        MapState::Missing => parts.push("the map is missing"),
        MapState::Outdated => parts.push("the map is outdated"),
        MapState::Ready => {}
    }
    if launcher.libfpv.is_none() {
        parts.push("libfpv is missing");
    }
    format!("Can't play: {}. Build again to repair it", parts.join(", "))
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

/// Clears `assets\` and `libfpv\` and sets both up again: libfpv first (quick, and it needs the network), then
/// the map.
fn start_setup(shared: Arc<Mutex<Shared>>, game: PathBuf) {
    let set = {
        let shared = shared.clone();
        move |fraction: f32, line: &str| {
            let mut s = shared.lock().unwrap();
            s.job = Some(Job {
                fraction,
                line: line.to_owned(),
                result: None,
            });
        }
    };
    set(0.0, "Checking the latest libfpv");
    std::thread::spawn(move || {
        const LIBFPV_SHARE: f32 = 0.15;
        let result = setup::latest_libfpv()
            .and_then(|release| {
                setup::install_libfpv(&release, &|line| set(0.02, line))?;
                shared.lock().unwrap().latest = Some(Some(release.version));
                Ok(())
            })
            .and_then(|()| {
                set(LIBFPV_SHARE, "Converting the map");
                setup::convert_map(&game, &|done, total, _| {
                    let f = done as f32 / total.max(1) as f32;
                    set(
                        LIBFPV_SHARE + (1.0 - LIBFPV_SHARE) * f,
                        &format!("Converting the map: {done} of {total} zones"),
                    );
                })
            });
        let mut s = shared.lock().unwrap();
        let job = s.job.get_or_insert(Job {
            fraction: 1.0,
            line: String::new(),
            result: None,
        });
        job.result = Some(result);
    });
}

/// Takes in the other threads' results.
fn poll(mut launcher: ResMut<Launcher>, time: Res<Time>, mut recheck: Local<Timer>) {
    if recheck.duration().is_zero() {
        *recheck = Timer::from_seconds(1.0, TimerMode::Repeating);
    }
    if recheck.tick(time.delta()).just_finished() && !launcher.busy {
        launcher.recheck();
    }
    let mut s = launcher.shared.lock().unwrap();
    let picked = s.picked.take();
    let finished = s.job.as_mut().and_then(|j| j.result.take());
    let progress = s.job.as_ref().map(|j| (j.fraction, j.line.clone()));
    let shortcut = s.shortcut.take();
    drop(s);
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
    if let Some(result) = finished {
        launcher.shared.lock().unwrap().job = None;
        launcher.busy = false;
        launcher.recheck();
        launcher.message = Some(match result {
            Ok(()) => ("Built. Ready to play".into(), TEXT),
            Err(e) => (e, WARN),
        });
    } else if let Some((_, line)) = progress {
        launcher.message = Some((line, TEXT));
    }
}

#[allow(clippy::too_many_arguments)]
fn refresh(
    launcher: Res<Launcher>,
    mut texts: ParamSet<(
        Single<&mut Text, With<GameText>>,
        Single<(&mut Text, &mut Node), With<GameHint>>,
        Single<&mut Text, With<MapText>>,
        Single<&mut Text, With<LibfpvText>>,
        Single<(&mut Text, &mut TextColor), With<ProgressText>>,
    )>,
    mut progress: Single<&mut Visibility, With<Progress>>,
    mut bar: Single<&mut Node, (With<ProgressBar>, Without<GameHint>)>,
    mut fill: Single<&mut Node, (With<ProgressFill>, Without<ProgressBar>, Without<GameHint>)>,
    mut buttons: Query<
        (Entity, &Action, &Children, &mut Node),
        (
            Without<ProgressBar>,
            Without<ProgressFill>,
            Without<GameHint>,
        ),
    >,
    mut captions: Query<&mut TextColor, (With<Caption>, Without<ProgressText>)>,
    mut statuses: Query<
        (&Status, &mut Text, &mut TextColor),
        (
            Without<Caption>,
            Without<ProgressText>,
            Without<GameText>,
            Without<GameHint>,
            Without<MapText>,
            Without<LibfpvText>,
        ),
    >,
    mut commands: Commands,
) {
    let s = launcher.shared.lock().unwrap();
    let latest = s.latest.clone();
    let fraction = s.job.as_ref().map(|j| j.fraction);
    drop(s);

    let valid = launcher.game_valid();
    texts.p0().0 = match &launcher.game {
        Some(g) => g.display().to_string(),
        None => "Not selected".into(),
    };
    {
        let mut hint = texts.p1();
        let (text, node) = &mut *hint;
        let message = match &launcher.game {
            _ if valid => "",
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
    texts.p2().0 = match launcher.map {
        MapState::Ready => "Converted",
        MapState::Outdated => "Outdated, build again",
        MapState::Missing => "Not built",
    }
    .into();
    texts.p3().0 = match (&launcher.libfpv, latest.flatten()) {
        (None, _) => "Not installed".into(),
        (Some(v), Some(l)) if *v != l => format!("{v}, update {l} available"),
        (Some(v), _) => v.clone(),
    };
    {
        let mut p = texts.p4();
        let (text, color) = &mut *p;
        match &launcher.message {
            Some((m, c)) => {
                text.0 = m.clone();
                color.0 = *c;
                **progress = Visibility::Inherited;
            }
            None => **progress = Visibility::Hidden,
        }
    }
    bar.display = if fraction.is_some() {
        Display::Flex
    } else {
        Display::None
    };
    fill.width = percent(fraction.unwrap_or(0.0) * 100.0);

    let ready = launcher.ready();
    for (s, mut text, mut color) in &mut statuses {
        let good = match s {
            Status::Game => valid,
            Status::Map => launcher.map == MapState::Ready,
            Status::Libfpv => launcher.libfpv.is_some(),
        };
        let (icon, c) = if good {
            (ICON_CHECK, GOOD)
        } else {
            (ICON_CROSS, WARN)
        };
        if text.0 != icon {
            text.0 = icon.into();
        }
        color.set_if_neq(TextColor(c));
    }

    for (entity, action, children, mut node) in &mut buttons {
        let shown = match action {
            Action::Browse | Action::Shortcut => true,
            Action::Build => !ready,
            Action::Play => ready,
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        let enabled = !launcher.busy
            && match action {
                Action::Browse | Action::Shortcut => true,
                Action::Build => valid,
                Action::Play => ready,
            };
        if enabled {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else {
            commands.entity(entity).insert(InteractionDisabled);
        }
        let color = match (enabled, action) {
            (false, _) => MUTED,
            (true, Action::Build | Action::Play) => PANEL,
            (true, _) => TEXT,
        };
        for &child in children {
            if let Ok(mut c) = captions.get_mut(child) {
                c.set_if_neq(TextColor(color));
            }
        }
    }
}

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
        if matches!(action, Action::Build | Action::Play) {
            border.set_if_neq(BorderColor::all(if disabled {
                BUTTON_BORDER
            } else {
                color
            }));
        }
    }
}
