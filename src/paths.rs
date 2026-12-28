//! Where the app keeps its files: one portable folder, `thpg_fpv\` next to the exe, so deleting it uninstalls.
//!
//! It holds `assets\` (the converted map), `libfpv\`, `cache\` (the baked lighting, the DLSS runtime), `screenshots\`,
//! `config.ini` (`config`) and, in dev builds, `reports\`.
//!
//! The data files ([`DataFile`]) are built into the exe from `data\`. Dev builds (`crate::DEV`) read and save them on
//! disk, so the in-game editors can change them.
//!
//! A dev build in the repo also uses `<repo>\thpg_fpv\` as its home, however it's started. `THPG_HOME` overrides it.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use bevy::log::error;
use serde::{Serialize, de::DeserializeOwned};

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

/// What can be made again: the baked lighting (`gi`) and the DLSS runtime (`setup::dlss`).
pub fn cache() -> PathBuf {
    home().join("cache")
}

/// Report mode's output.
pub fn reports() -> PathBuf {
    home().join("reports")
}

/// The game folder and settings (`config`).
pub fn config_file() -> PathBuf {
    home().join("config.ini")
}

/// A file of `data\`, built into the exe ([`data_file!`](crate::data_file)). Dev builds read and save it on disk: in
/// `THPG_DATA`, else the repo's `data\`, else the home folder.
pub struct DataFile {
    pub name: &'static str,
    pub built_in: &'static [u8],
}

/// The [`DataFile`] with this path in `data\`.
#[macro_export]
macro_rules! data_file {
    ($name:literal) => {
        $crate::paths::DataFile {
            name: $name,
            built_in: include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/", $name)),
        }
    };
}

impl DataFile {
    fn path(&self) -> PathBuf {
        let dir = std::env::var_os("THPG_DATA")
            .map(PathBuf::from)
            .or_else(|| Some(repo()?.join("data")));
        dir.unwrap_or_else(|| home().to_owned()).join(self.name)
    }

    /// In dev builds the copy on disk if there is one, else the built-in one.
    pub fn read(&self) -> Vec<u8> {
        if crate::DEV
            && let Ok(saved) = std::fs::read(self.path())
        {
            return saved;
        }
        self.built_in.to_owned()
    }

    pub fn write(&self, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
        let path = self.path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, contents)
    }

    /// As JSON. A saved copy that doesn't parse is reported and left out.
    pub fn load<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.read()).unwrap_or_else(|e| {
            error!("{}: {e}. Using the built-in copy", self.name);
            serde_json::from_slice(self.built_in).expect("built-in data file")
        })
    }

    pub fn save(&self, value: &impl Serialize) -> std::io::Result<()> {
        self.write(serde_json::to_string_pretty(value)? + "\n")
    }
}

/// What a JSON data file holds.
pub trait Data: Serialize + DeserializeOwned {
    const FILE: DataFile;

    fn load() -> Self {
        Self::FILE.load()
    }

    fn save(&self) -> std::io::Result<()> {
        Self::FILE.save(self)
    }
}
