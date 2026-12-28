//! Screenshots without our UI and outlines: F12, anywhere in the game, into `screenshots\` in the home folder, and the
//! reports' (`inspect::report`).
//! libfpv's own (the OSD, even under the pause menu, and its F8 overlay) stays in the picture.

use std::path::PathBuf;

use bevy::{
    camera::visibility::VisibilitySystems,
    gizmos::config::GizmoConfigStore,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk},
};

use crate::{inspect::Inspect, paths};

/// Frames from hiding the UI to the shot.
const SETTLE_FRAMES: u32 = 2;
/// The same in an inspection mode: temporal anti-aliasing (DLSS) keeps its outlines for a while.
const OUTLINE_SETTLE_FRAMES: u32 = 30;

/// The screenshot on its way, and what to restore after it.
#[derive(Resource, Default)]
pub struct Capture(Option<Shot>);

struct Shot {
    path: PathBuf,
    /// Frames to go until it is taken.
    wait: u32,
    hidden: Option<Hidden>,
}

/// What was showing.
struct Hidden {
    ui: Vec<(Entity, Visibility)>,
    /// Which gizmo groups were on, in the store's order.
    gizmos: Vec<bool>,
}

impl Capture {
    pub fn active(&self) -> bool {
        self.0.is_some()
    }

    /// Asks for a screenshot into `path`. Ignored while one is on its way.
    pub fn take(&mut self, path: PathBuf, inspect: &Inspect) {
        self.0.get_or_insert(Shot {
            path,
            wait: if inspect.active() {
                OUTLINE_SETTLE_FRAMES
            } else {
                SETTLE_FRAMES
            },
            hidden: None,
        });
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Capture>().add_systems(
        PostUpdate,
        capture.before(VisibilitySystems::VisibilityPropagate),
    );
}

/// Hides the UI after each Update, so nothing brings it back meanwhile, and takes the shot.
fn capture(
    keys: Res<ButtonInput<KeyCode>>,
    inspect: Res<Inspect>,
    mut capture: ResMut<Capture>,
    mut commands: Commands,
    mut roots: Query<(Entity, &mut Visibility), (With<Node>, Without<ChildOf>)>,
    mut gizmos: ResMut<GizmoConfigStore>,
) {
    if keys.just_pressed(KeyCode::F12)
        && let Some(path) = new_path()
    {
        capture.take(path, &inspect);
    }
    let Some(shot) = &mut capture.0 else { return };
    shot.hidden.get_or_insert_with(|| Hidden {
        ui: roots.iter().map(|(entity, v)| (entity, *v)).collect(),
        gizmos: gizmos.iter().map(|(_, c, _)| c.enabled).collect(),
    });
    for (_, mut visibility) in &mut roots {
        *visibility = Visibility::Hidden;
    }
    for (_, config, _) in gizmos.iter_mut() {
        config.enabled = false;
    }
    if shot.wait == 0 {
        // taken: only waiting for the image
        return;
    }
    shot.wait -= 1;
    if shot.wait > 0 {
        return;
    }
    let path = shot.path.clone();
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path))
        .observe(|_: On<ScreenshotCaptured>, mut commands: Commands| {
            commands.run_system_cached(restore);
        });
}

fn restore(
    mut capture: ResMut<Capture>,
    mut ui: Query<&mut Visibility>,
    mut gizmos: ResMut<GizmoConfigStore>,
) {
    let Some(hidden) = capture.0.take().and_then(|shot| shot.hidden) else {
        return;
    };
    for (entity, visibility) in hidden.ui {
        if let Ok(mut current) = ui.get_mut(entity) {
            *current = visibility;
        }
    }
    for ((_, config, _), enabled) in gizmos.iter_mut().zip(hidden.gizmos) {
        config.enabled = enabled;
    }
}

/// A new file named by the local date and time. `None` (logged) if the folder can't be made.
fn new_path() -> Option<PathBuf> {
    let dir = paths::home().join("screenshots");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        error!("screenshot: {}: {e}", dir.display());
        return None;
    }
    Some(dir.join(format!("{}.png", timestamp())))
}

#[cfg(windows)]
fn timestamp() -> String {
    // SAFETY: the call only writes the struct
    let t = unsafe {
        let mut time = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time);
        time
    };
    format!(
        "{}-{:02}-{:02}_{:02}-{:02}-{:02}-{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

#[cfg(not(windows))]
fn timestamp() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
        .to_string()
}
