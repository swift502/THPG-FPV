//! Where the app keeps its files: one portable folder, `thpg_fpv\` next to the exe, so deleting it uninstalls.
//! `THPG_HOME` points elsewhere (the dev scripts use `<repo>\thpg_fpv`).
//!
//! It holds `assets\` (the converted map), `libfpv\`, `reports\`, `game_path.txt` and the player's edits of
//! the editable data files (`no_collision.json`, `tunnel.json`), whose defaults are built into the exe from
//! `data\`. With `THPG_DATA` set (the dev scripts: `<repo>\data`), those are read and saved there instead.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub fn home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::var_os("THPG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|e| Some(e.parent()?.join("thpg_fpv")))
                    .unwrap_or_else(|| PathBuf::from("thpg_fpv"))
            });
        std::path::absolute(&dir).unwrap_or(dir)
    })
}

/// The converted map.
pub fn assets() -> PathBuf {
    home().join("assets")
}

/// libfpv's DLL and runtime.
pub fn libfpv() -> PathBuf {
    home().join("libfpv")
}

/// Report mode's output.
pub fn reports() -> PathBuf {
    home().join("reports")
}

/// The remembered game folder.
pub fn game_path_file() -> PathBuf {
    home().join("game_path.txt")
}

/// An editable data file's path: `THPG_DATA\<name>`, else in the home folder.
fn data_file(name: &str) -> PathBuf {
    match std::env::var_os("THPG_DATA") {
        Some(dir) => Path::new(&dir).join(name),
        None => home().join(name),
    }
}

/// An editable data file: the saved copy, else the built-in default.
pub fn read_data(name: &str, default: &str) -> String {
    std::fs::read_to_string(data_file(name)).unwrap_or_else(|_| default.to_owned())
}

pub fn write_data(name: &str, contents: &str) -> std::io::Result<()> {
    let path = data_file(name);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, contents)
}
