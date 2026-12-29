//! Setting up the home folder (`paths`): the map, converted from the player's game, and libfpv (`libfpv`). Each is
//! built in a temporary folder beside its place and swapped in when complete, so a failed or cancelled setup never
//! leaves half of one.

pub mod dlss;
pub mod launcher;
mod libfpv;

use std::{
    fmt::Display,
    path::{Path, PathBuf},
};

use crate::{convert, paths};

pub use libfpv::{
    LIBFPV_VERSION, cli_install_libfpv, install_libfpv, libfpv_accepted, libfpv_ready,
    libfpv_version, pinned_libfpv,
};

/// Prefixes an error with what was being done.
trait Context<T> {
    fn context(self, doing: impl Display) -> Result<T, String>;
}

impl<T, E: Display> Context<T> for Result<T, E> {
    fn context(self, doing: impl Display) -> Result<T, String> {
        self.map_err(|e| format!("{doing}: {e}"))
    }
}

/// Stamped into `assets\VERSION` by a full conversion. Bump it whenever the converter's output changes: the
/// launcher then asks to set up the map again.
pub const MAP_VERSION: &str = "65";

/// Whether the game can start: a current map and libfpv.
pub fn ready() -> bool {
    map_state() == MapState::Ready && libfpv_ready()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MapState {
    Missing,
    /// Converted by an older converter.
    Outdated,
    Ready,
}

pub fn map_state() -> MapState {
    let dir = paths::assets();
    if !dir.join("world.json").is_file() {
        return MapState::Missing;
    }
    match std::fs::read_to_string(dir.join("VERSION")) {
        Ok(v) if v.trim() == MAP_VERSION => MapState::Ready,
        _ => MapState::Outdated,
    }
}

/// The game folder from `config.ini` (`[launcher] game`).
pub fn remembered_game() -> Option<PathBuf> {
    crate::config::get("launcher", "game")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

pub fn remember_game(game: &Path) {
    let _ = crate::config::set("launcher", &[("game", game.to_string_lossy().into_owned())]);
}

fn remove_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).context(format_args!("removing {}", dir.display()))?;
    }
    Ok(())
}

/// Replaces `dest` with the finished `tmp`.
fn swap(tmp: &Path, dest: &Path) -> Result<(), String> {
    remove_dir(dest)?;
    std::fs::rename(tmp, dest).context(format_args!("moving {} into place", dest.display()))
}

/// An empty `dir`.
fn fresh_dir(dir: &Path) -> Result<(), String> {
    remove_dir(dir)?;
    std::fs::create_dir_all(dir).context(format_args!("creating {}", dir.display()))
}

/// What [`uninstall`] removes: the map, libfpv and any unfinished setup.
fn installed_dirs() -> [PathBuf; 4] {
    let home = paths::home();
    [
        paths::assets(),
        paths::libfpv(),
        home.join("assets.tmp"),
        home.join("libfpv.tmp"),
    ]
}

/// Whether there's anything for [`uninstall`] to remove.
pub fn installed() -> bool {
    installed_dirs().iter().any(|d| d.exists())
}

fn list_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            list_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Removes the map and libfpv (and any unfinished setup, and the baked lighting cache), keeping `config.ini`.
/// Deletes file by file, calling `progress(done, total)` after each.
pub fn uninstall(progress: &dyn Fn(usize, usize)) -> Result<(), String> {
    // the cache isn't part of `installed`: alone it isn't worth offering Uninstall for
    let dirs: Vec<PathBuf> = installed_dirs()
        .into_iter()
        .chain([paths::cache()])
        .collect();
    let mut files = Vec::new();
    for dir in &dirs {
        list_files(dir, &mut files);
    }
    let total = files.len();
    progress(0, total);
    for (i, file) in files.iter().enumerate() {
        std::fs::remove_file(file).context(format_args!("removing {}", file.display()))?;
        progress(i + 1, total);
    }
    for dir in &dirs {
        remove_dir(dir)?;
    }
    Ok(())
}

/// Converts the whole map from `game` into `assets\`. `progress` as in [`convert::convert`].
pub fn convert_map(
    game: &Path,
    progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> Result<(), String> {
    let tmp = paths::home().join("assets.tmp");
    fresh_dir(&tmp)?;
    let opts = convert::Options {
        game: game.to_owned(),
        out: tmp.clone(),
    };
    let result = convert::convert(&opts, progress).and_then(|()| {
        std::fs::write(tmp.join("VERSION"), MAP_VERSION).context("writing the map's VERSION")?;
        swap(&tmp, &paths::assets())
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    result
}
