//! Drone demo over Tony Hawk's Proving Ground's open world, rendered with stock
//! Bevy PBR. The map comes from `assets/`, written by `converter/convert.py`.

mod camera;
mod hud;
mod layers;
mod report;
mod screenshot;
mod sky;
mod world;

use bevy::{post_process::auto_exposure::AutoExposurePlugin, prelude::*};

fn main() {
    let screenshot = screenshot::from_args();

    let mut app = App::new();
    app.add_plugins((
        DefaultPlugins
            .set(AssetPlugin {
                file_path: world::ASSETS_DIR.into(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "THPG Drone".into(),
                    ..default()
                }),
                ..default()
            }),
        AutoExposurePlugin,
        layers::plugin,
        world::plugin,
        sky::plugin,
        camera::plugin,
        hud::plugin,
        report::plugin,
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
