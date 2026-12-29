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
mod env;
mod fpv;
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
    gltf::GltfPlugin,
    post_process::auto_exposure::AutoExposurePlugin,
    prelude::*,
    render::{
        RenderPlugin,
        settings::{Backends, WgpuSettings},
    },
    window::PresentMode,
};

/// Whether this is a dev build (the `dev` feature, on by default). Published builds hold the same code, but there the
/// inspection modes can't be turned on (`inspect`), the data files are the built-in ones (`paths`) and only the pinned
/// libfpv is accepted (`setup`).
const DEV: bool = cfg!(feature = "dev");

/// Writes output to the parent's console when started from a terminal. Redirected output (cargo run, pipes)
/// already has its handles and is left alone.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY: neither takes a pointer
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
            // the converter's foliage sway
            .set(GltfPlugin::default().add_custom_vertex_attribute("SWAY", bevy::pbr::SWAY))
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
        // before the renderer: its observers prepare a loaded zone's meshes for the bake
        world::plugin,
        render::plugin,
        fpv::plugin,
        ui::plugin,
        inspect::plugin,
    ));
    if let Some(request) = screenshot {
        app.add_plugins(screenshot::plugin).insert_resource(request);
    }
    app.run();
    render::display::release_cursor();
}
