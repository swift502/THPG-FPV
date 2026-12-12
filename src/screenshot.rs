//! `--screenshot <path>`: once the map has loaded, wait for the image to
//! settle (pipeline compilation, auto exposure), save it, then exit.

use std::path::PathBuf;

use bevy::{
    prelude::*,
    render::view::screenshot::{save_to_disk, Screenshot},
};

const DELAY_SECS: f32 = 8.0;

#[derive(Resource)]
pub struct ScreenshotRequest {
    path: PathBuf,
    elapsed: f32,
    taken: bool,
}

pub fn from_args() -> Option<ScreenshotRequest> {
    match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => None,
        [flag, path] if flag == "--screenshot" => Some(ScreenshotRequest {
            path: path.into(),
            elapsed: 0.0,
            taken: false,
        }),
        _ => panic!("usage: thpg_drone [--screenshot out.png]"),
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, take_screenshot);
}

fn take_screenshot(
    mut request: ResMut<ScreenshotRequest>,
    mut commands: Commands,
    mut exit: MessageWriter<AppExit>,
    roots: Query<&WorldAssetRoot>,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
) {
    if request.elapsed == 0.0 && !roots.iter().all(|r| asset_server.is_loaded_with_dependencies(&r.0)) {
        return;
    }
    request.elapsed += time.delta_secs();
    if !request.taken && request.elapsed >= DELAY_SECS {
        request.taken = true;
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(request.path.clone()));
    } else if request.elapsed >= DELAY_SECS + 1.0 {
        exit.write(AppExit::Success);
    }
}
