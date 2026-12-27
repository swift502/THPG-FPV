//! `--screenshot <path>`: once the map has loaded, wait for the image to settle (pipeline compilation, auto
//! exposure), save it, then exit. GI is off, or in dev builds a saved bake's with `--gi <file>`.
//! The UI is hidden and the cursor is never grabbed. Auto exposure adapts faster to keep the wait short. The layered
//! materials' textures, loaded once the scenes spawn, are waited for before the delay ends. Assets that fail to load
//! count as loaded, and every phase has a time limit, so it always exits.

use std::path::PathBuf;

use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState},
    post_process::auto_exposure::AutoExposure,
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
};

const DELAY_SECS: f32 = 2.0;
/// Give up waiting for the map to load after this long, and take the shot anyway.
const LOAD_TIMEOUT_SECS: f32 = 6.0;
/// Give up waiting for the screenshot file after this long.
const SAVE_TIMEOUT_SECS: f32 = 1.5;
/// Hard limit for the whole run, from launch.
const WATCHDOG_SECS: f32 = 20.0;

#[derive(Resource, Default)]
pub struct ScreenshotRequest {
    path: PathBuf,
    #[cfg(feature = "dev")]
    gi: Option<PathBuf>,
    /// Seconds spent waiting for the map.
    loading: f32,
    loaded: bool,
    /// Seconds since the map loaded.
    elapsed: f32,
    taken: bool,
    taken_at: f32,
}

/// `args`: the command line after the program, without `--play`.
pub fn from_args(args: &[String]) -> Option<ScreenshotRequest> {
    let request = match args {
        [] => return None,
        [flag, path] if flag == "--screenshot" => ScreenshotRequest {
            path: path.into(),
            ..default()
        },
        #[cfg(feature = "dev")]
        [flag, path, option, file] if flag == "--screenshot" && option == "--gi" => {
            ScreenshotRequest {
                path: path.into(),
                gi: Some(file.into()),
                ..default()
            }
        }
        _ => usage(),
    };
    watchdog();
    Some(request)
}

fn usage() -> ! {
    #[cfg(feature = "dev")]
    eprintln!("usage: thpg_fpv [--play] --screenshot out.png [--gi lighting.bin]");
    #[cfg(not(feature = "dev"))]
    eprintln!("usage: thpg_fpv [--play] --screenshot out.png");
    std::process::exit(1)
}

/// Ends the process if the screenshot hasn't finished in time. The limits in
/// `take_screenshot` only help while the app loop runs; this also covers a
/// stalled loop (e.g. a window that stops being redrawn).
fn watchdog() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs_f32(WATCHDOG_SECS));
        eprintln!("screenshot: no result after {WATCHDOG_SECS} s, giving up");
        crate::render::camera::release_cursor();
        std::process::exit(2);
    });
}

pub fn plugin(app: &mut App) {
    app.add_systems(PreStartup, configure).add_systems(
        Update,
        (fast_exposure, (wait_for_map, take_screenshot).chain()),
    );
}

/// Waits for the zones' scenes, logging progress every second, up to `LOAD_TIMEOUT_SECS`.
fn wait_for_map(
    mut request: ResMut<ScreenshotRequest>,
    roots: Query<&WorldAssetRoot>,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
) {
    if request.loaded {
        return;
    }
    request.loading += time.delta_secs();
    let done = roots.iter().all(|r| {
        matches!(
            asset_server.get_recursive_dependency_load_state(&r.0),
            Some(RecursiveDependencyLoadState::Loaded | RecursiveDependencyLoadState::Failed(_))
        )
    });
    if !done && request.loading < LOAD_TIMEOUT_SECS {
        let second = request.loading as u32;
        if second > 0 && (request.loading - time.delta_secs()) as u32 != second {
            let loaded = roots
                .iter()
                .filter(|r| asset_server.is_loaded_with_dependencies(&r.0))
                .count();
            info!(
                "screenshot: {loaded} of {} scenes loaded after {second} s",
                roots.iter().count()
            );
        }
        return;
    }
    if !done {
        for r in &roots {
            if !asset_server.is_loaded_with_dependencies(&r.0) {
                warn!(
                    "screenshot: {:?} still {:?} after {LOAD_TIMEOUT_SECS} s, taking the screenshot anyway",
                    r.0.path(),
                    asset_server.get_recursive_dependency_load_state(&r.0)
                );
            }
        }
    }
    request.loaded = true;
}

/// After `DELAY_SECS` and the layered textures, takes the shot, then exits once it is saved.
#[allow(clippy::too_many_arguments)]
fn take_screenshot(
    mut request: ResMut<ScreenshotRequest>,
    mut commands: Commands,
    mut exit: MessageWriter<AppExit>,
    asset_server: Res<AssetServer>,
    layered: Res<Assets<crate::render::layers::LayeredMaterial>>,
    mut ui: Query<&mut Visibility, (With<Node>, Without<ChildOf>)>,
    time: Res<Time>,
    #[cfg(feature = "dev")] baker: Res<crate::render::gi::Baker>,
) {
    if !request.loaded {
        return;
    }
    // the delay starts once the bake shows, for the exposure to settle under it
    #[cfg(feature = "dev")]
    if baker.waiting_for_replay() && !request.taken {
        return;
    }
    request.elapsed += time.delta_secs();
    // the layered materials are made as the scenes spawn; their textures load after that
    let textures = layered.iter().all(|(_, m)| {
        m.extension.images().all(|h| {
            matches!(
                asset_server.get_load_state(h),
                None | Some(LoadState::Loaded | LoadState::Failed(_))
            )
        })
    });
    if !request.taken
        && request.elapsed >= DELAY_SECS
        && (textures || request.elapsed >= DELAY_SECS + LOAD_TIMEOUT_SECS)
    {
        if !textures {
            warn!("screenshot: layered textures still loading, taking the screenshot anyway");
        }
        // a stale file from an earlier run would end the wait below early
        let _ = std::fs::remove_file(&request.path);
        request.taken = true;
        // no UI in the shot, as in reports
        for mut v in &mut ui {
            *v = Visibility::Hidden;
        }
        request.taken_at = request.elapsed;
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(request.path.clone()));
    } else if request.taken
        && (request.path.exists() || request.elapsed >= request.taken_at + SAVE_TIMEOUT_SECS)
    {
        if !request.path.exists() {
            error!("screenshot was not saved to {}", request.path.display());
        }
        exit.write(AppExit::Success);
    }
}

/// Turns GI off, or shows the given bake: a file, or a report's `lighting_cache` (relative to its folder).
fn configure(
    mut gi: ResMut<crate::render::gi::GiSettings>,
    #[cfg(feature = "dev")] request: Res<ScreenshotRequest>,
    #[cfg(feature = "dev")] mut sun: ResMut<crate::render::sky::SunAngles>,
    #[cfg(feature = "dev")] mut baker: ResMut<crate::render::gi::Baker>,
) {
    gi.enabled = false;
    #[cfg(feature = "dev")]
    if let Some(path) = &request.gi {
        let path = if path.starts_with("lighting") && !path.exists() {
            crate::paths::reports().join(path)
        } else {
            path.clone()
        };
        if !baker.replay(&path, &mut gi, &mut sun) {
            warn!(
                "No compatible lighting cache at {}, capturing without GI",
                path.display()
            );
        }
    }
}

fn fast_exposure(mut cameras: Query<&mut AutoExposure, Added<AutoExposure>>) {
    for mut exposure in &mut cameras {
        exposure.speed_brighten = 15.0;
        exposure.speed_darken = 15.0;
    }
}
