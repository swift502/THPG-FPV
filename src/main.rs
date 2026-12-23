//! FPV drone simulator over Tony Hawk's Proving Ground's open world. libfpv flies the drone (`fpv`, `drone`); the
//! map comes from `assets/` in the home folder (`paths`), written by the converter (`convert`).
//!
//! `thpg_fpv` opens the launcher (`launcher`); `--play` (or `--screenshot`) starts the game, falling back to the
//! launcher while setup is incomplete. `--convert` and `--install-libfpv` are command-line setup steps.
//!
//! The exe is a Windows GUI program, so no console opens. Started from a terminal, it writes to that terminal's
//! console (`attach_console`).

#![windows_subsystem = "windows"]

mod config;
mod convert;
mod fpv;
#[cfg(feature = "dev")]
mod inspect;
mod paths;
mod render;
mod screenshot;
mod setup;
mod shaders;
mod ui;
mod world;

use std::num::NonZero;

use bevy::{
    post_process::auto_exposure::AutoExposurePlugin,
    prelude::*,
    render::{
        RenderPlugin,
        settings::{Backends, WgpuSettings},
    },
    window::PresentMode,
};

/// Writes output to the parent's console when started from a terminal. Redirected output (cargo run, pipes)
/// already has its handles and is left alone.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(id: u32) -> isize;
        fn AttachConsole(pid: u32) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE) == 0 {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() {
    #[cfg(windows)]
    attach_console();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--convert") => std::process::exit(convert::cli(&args[1..])),
        Some("--install-libfpv") => std::process::exit(setup::cli_install_libfpv(&args[1..])),
        _ => {}
    }
    let play = args.iter().any(|a| a == "--play");
    args.retain(|a| a != "--play");
    let screenshot = screenshot::from_args(&args);
    if (play || screenshot.is_some()) && setup::ready() {
        game(screenshot);
    } else if screenshot.is_some() {
        eprintln!(
            "not set up: no current map or libfpv in {}",
            paths::home().display()
        );
        std::process::exit(1);
    } else {
        setup::launcher::run();
    }
}

fn game(screenshot: Option<screenshot::ScreenshotRequest>) {
    if let Err(e) = setup::dlss::install() {
        eprintln!("DLSS runtime unavailable: {e}");
    }
    let mut app = App::new();
    app.insert_resource(bevy::anti_alias::dlss::DlssProjectId(
        bevy::asset::uuid::uuid!("79d7c635-c69e-43b9-841d-fb69cccc36f5"),
    ));
    app.add_plugins((
        DefaultPlugins
            .set(AssetPlugin {
                file_path: paths::assets().to_string_lossy().into_owned(),
                ..default()
            })
            // Vulkan: the backend the app is tuned on
            .set(RenderPlugin {
                render_creation: WgpuSettings {
                    backends: Some(Backends::VULKAN),
                    ..default()
                }
                .into(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "THPG FPV".into(),
                    // With a single frame in flight the CPU and GPU take turns,
                    // increasing pose-to-completion latency on the RTX 3070.
                    present_mode: PresentMode::Immediate,
                    desired_maximum_frame_latency: NonZero::new(2),
                    ..default()
                }),
                ..default()
            }),
        AutoExposurePlugin,
    ));
    app.add_plugins((
        shaders::plugin,
        render::layers::plugin,
        render::water::plugin,
        world::plugin,
        world::zones::plugin,
        render::sky::plugin,
        render::camera::plugin,
        fpv::plugin,
        fpv::drone::plugin,
        ui::hud::plugin,
        render::gi::plugin,
        ui::menu::plugin,
        fpv::audio::plugin,
        fpv::video::plugin,
        ui::window_icon::plugin,
    ));
    app.add_plugins((render::warmup::plugin, render::latency::plugin));
    #[cfg(feature = "dev")]
    app.add_plugins(inspect::plugin);
    if std::env::var("THPG_PROFILE").is_ok() {
        app.add_plugins(render::batches::plugin);
        app.add_plugins((
            bevy::render::diagnostic::RenderDiagnosticsPlugin,
            bevy::diagnostic::EntityCountDiagnosticsPlugin::default(),
            bevy::diagnostic::LogDiagnosticsPlugin::default(),
        ));
    }
    if let Some(request) = screenshot {
        app.add_plugins(screenshot::plugin).insert_resource(request);
    }
    app.run();
    render::camera::release_cursor();
}
