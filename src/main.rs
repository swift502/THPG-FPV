//! Drone demo over Tony Hawk's Proving Ground's open world, rendered with stock
//! Bevy PBR. The map comes from `assets/` in the home folder (`paths`), written by the converter (`convert`).
//!
//! `thpg_fpv` opens the launcher (`launcher`); `--play` (or `--screenshot`) starts the game, falling back to the
//! launcher while setup is incomplete. `--convert` and `--install-libfpv` are command-line setup steps.
//!
//! The exe is a Windows GUI program, so no console opens. Started from a terminal, it writes to that terminal's
//! console (`attach_console`).

#![windows_subsystem = "windows"]

mod audio;
mod camera;
mod config;
mod convert;
mod drone;
mod fpv;
mod gi;
mod hud;
mod icon;
mod launcher;
mod layers;
mod menu;
mod paths;
#[cfg(feature = "dev")]
mod report;
mod screenshot;
mod setup;
mod sky;
mod tunnel;
mod video;
mod water;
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
    if !setup::ready() {
        if screenshot.is_some() {
            eprintln!(
                "not set up: no current map or libfpv in {}",
                paths::home().display()
            );
            std::process::exit(1);
        }
        launcher::run();
    } else if play || screenshot.is_some() {
        game(screenshot);
    } else {
        launcher::run();
    }
}

fn game(screenshot: Option<screenshot::ScreenshotRequest>) {
    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins
            .set(AssetPlugin {
                file_path: paths::assets().to_string_lossy().into_owned(),
                ..default()
            })
            // Vulkan: the backend the app is tuned on (and the one Solari needs)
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
                    // FPV wants low input lag: no vsync. Two frames in flight let the CPU record the next frame
                    // while the GPU draws this one; with one, they take turns (58 vs 74 FPS here)
                    present_mode: PresentMode::AutoNoVsync,
                    desired_maximum_frame_latency: NonZero::new(2),
                    ..default()
                }),
                ..default()
            }),
        // caps the framerate by sleeping before input is read, not after (see camera::DisplaySettings)
        bevy_framepace::FramepacePlugin,
        AutoExposurePlugin,
    ));
    app.add_plugins((
        layers::plugin,
        water::plugin,
        world::plugin,
        sky::plugin,
        camera::plugin,
        fpv::plugin,
        drone::plugin,
        hud::plugin,
        gi::plugin,
        menu::plugin,
        tunnel::plugin,
        audio::plugin,
        video::plugin,
        icon::plugin,
    ));
    #[cfg(feature = "dev")]
    app.add_plugins(report::plugin);
    if std::env::var("THPG_PROFILE").is_ok() {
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
    camera::release_cursor();
}
