//! Where the app keeps its files: one portable folder, `thpg_fpv\` next to the exe, so deleting it uninstalls.
//!
//! It holds `assets\` (the converted map), `libfpv\`, `cache\` (the baked lighting), `config.ini` (`config`) and, in
//! dev builds, `reports\`.
//!
//! The data files (the material tags, `portals.json`, `zone_display.json`, `zone_cells.bin`) are built into the exe
//! from `data\`. Dev builds (the `dev` feature) read and save them on disk, so the in-game editors can change them: in
//! `THPG_DATA`, else the repo's `data\` when the exe is in `<repo>\target\<profile>\`, else the home folder.
//!
//! A dev build in the repo also uses `<repo>\thpg_fpv\` as its home, however it's started. `THPG_HOME` overrides it.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use bevy::log::error;
use serde::de::DeserializeOwned;

pub fn home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = std::env::var_os("THPG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(repo()?.join("thpg_fpv")))
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|e| Some(e.parent()?.join("thpg_fpv")))
                    .unwrap_or_else(|| PathBuf::from("thpg_fpv"))
            });
        std::path::absolute(&dir).unwrap_or(dir)
    })
}

/// The repository, when this is a dev build: the exe in `target\<profile>\` under a folder with `Cargo.toml`.
fn repo() -> Option<&'static Path> {
    static REPO: OnceLock<Option<PathBuf>> = OnceLock::new();
    REPO.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let target = exe.parent()?.parent()?;
        let repo = target.parent()?;
        (target.file_name()? == "target" && repo.join("Cargo.toml").is_file())
            .then(|| repo.to_owned())
    })
    .as_deref()
}

/// The converted map.
pub fn assets() -> PathBuf {
    home().join("assets")
}

/// libfpv's DLL and runtime.
pub fn libfpv() -> PathBuf {
    home().join("libfpv")
}

/// Saved results that are slow to compute: the baked lighting (`gi`).
pub fn cache() -> PathBuf {
    home().join("cache")
}

/// Report mode's output.
#[cfg(feature = "dev")]
pub fn reports() -> PathBuf {
    home().join("reports")
}

/// The game folder and settings (`config`).
pub fn config_file() -> PathBuf {
    home().join("config.ini")
}

/// A data file's path on disk (dev builds): `THPG_DATA\<name>`, else the repo's `data\`, else the home folder.
#[cfg(feature = "dev")]
fn data_file(name: &str) -> PathBuf {
    match std::env::var_os("THPG_DATA") {
        Some(dir) => Path::new(&dir).join(name),
        None => match repo() {
            Some(repo) => repo.join("data").join(name),
            None => home().join(name),
        },
    }
}

/// A data file: in dev builds the copy on disk if there is one, else the built-in `default`.
pub fn read_data(name: &str, default: &[u8]) -> Vec<u8> {
    #[cfg(feature = "dev")]
    if let Ok(saved) = std::fs::read(data_file(name)) {
        return saved;
    }
    #[cfg(not(feature = "dev"))]
    let _ = name;
    default.to_owned()
}

/// A JSON data file, as [`read_data`]. A saved copy that doesn't parse is reported and left out.
pub fn read_json<T: DeserializeOwned>(name: &str, default: &[u8]) -> T {
    serde_json::from_slice(&read_data(name, default)).unwrap_or_else(|e| {
        error!("{name}: {e}. Using the built-in copy");
        serde_json::from_slice(default).expect("built-in data file")
    })
}

#[cfg(feature = "dev")]
pub fn write_data(name: &str, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = data_file(name);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, contents)
}

#[cfg(feature = "dev")]
pub fn write_json(name: &str, value: &impl serde::Serialize) -> std::io::Result<()> {
    write_data(name, serde_json::to_string_pretty(value)? + "\n")
}
