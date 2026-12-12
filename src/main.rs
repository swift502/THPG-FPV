//! Drone demo in Tony Hawk's Proving Ground's Lansdowne, rendered with stock
//! Bevy PBR. The map comes from `assets/`, written by `converter/convert.py`.

mod camera;
mod hud;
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
        world::plugin,
        sky::plugin,
        camera::plugin,
        hud::plugin,
    ));
    if let Some(request) = screenshot {
        app.add_plugins(screenshot::plugin).insert_resource(request);
    }
    app.run();
}
