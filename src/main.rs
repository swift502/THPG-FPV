//! Drone demo over Tony Hawk's Proving Ground's open world, rendered with stock
//! Bevy PBR. The map comes from `assets/`, written by `converter/convert.py`.

mod audio;
mod camera;
mod drone;
mod fpv;
mod gi;
mod hud;
mod layers;
mod menu;
mod report;
mod screenshot;
mod sky;
mod tunnel;
mod video;
mod world;

use std::num::NonZero;

use bevy::{
    anti_alias::dlss::DlssProjectId,
    post_process::auto_exposure::AutoExposurePlugin,
    prelude::*,
    render::{
        RenderPlugin,
        settings::{Backends, WgpuSettings},
    },
    window::PresentMode,
};

fn main() {
    let screenshot = screenshot::from_args();

    let mut app = App::new();
    // identifies the app to NVIDIA's DLSS runtime; must exist before the renderer starts
    app.insert_resource(DlssProjectId(bevy::asset::uuid::uuid!(
        "dfd95e1e-ba03-4edc-bcde-995a28a8d4ab"
    )));
    app.register_asset_source(
        "data",
        bevy::asset::io::AssetSourceBuilder::platform_default(world::DATA_DIR, None),
    );
    app.add_plugins((
        DefaultPlugins
            .set(AssetPlugin {
                file_path: world::ASSETS_DIR.into(),
                ..default()
            })
            // DLSS (and later Solari) run on Vulkan only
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
                    title: "THPG Drone".into(),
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
        world::plugin,
        sky::plugin,
        camera::plugin,
        fpv::plugin,
        drone::plugin,
        hud::plugin,
        gi::plugin,
        report::plugin,
        menu::plugin,
        tunnel::plugin,
        audio::plugin,
        video::plugin,
    ));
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
}
