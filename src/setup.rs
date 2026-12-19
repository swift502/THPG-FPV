//! Setting up the home folder (`paths`): the map, converted from the player's game, and libfpv, downloaded from
//! its latest GitHub release. Each is built in a temporary folder beside its place and swapped in when complete,
//! so a failed or cancelled setup never leaves half of one. Used by the launcher and `--install-libfpv`.

use std::{
    fmt::Display,
    path::{Path, PathBuf},
};

use crate::{convert, paths};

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
pub const MAP_VERSION: &str = "10";

const LIBFPV_RELEASE: &str = "https://api.github.com/repos/hammerill/libfpv/releases/latest";

/// Whether the game can start: a current map and libfpv.
pub fn ready() -> bool {
    map_state() == MapState::Ready && libfpv_version().is_some()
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

/// The installed libfpv's version.
pub fn libfpv_version() -> Option<String> {
    let dir = paths::libfpv();
    if !dir.join("libfpv.dll").is_file() || !dir.join("libfpv-server.exe").is_file() {
        return None;
    }
    std::fs::read_to_string(dir.join("VERSION"))
        .ok()
        .map(|v| v.trim().to_owned())
}

/// The game folder from `config.ini` (`[launcher] game`). An older home folder's `game_path.txt` moves there.
pub fn remembered_game() -> Option<PathBuf> {
    let old = paths::home().join("game_path.txt");
    if let Ok(text) = std::fs::read_to_string(&old) {
        remember_game(Path::new(text.trim()));
        let _ = std::fs::remove_file(old);
    }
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

fn agent() -> ureq::Agent {
    use ureq::tls::{TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .build(),
        )
        .user_agent("thpg-fpv")
        .build()
        .into()
}

/// A libfpv release: its version and download links by file name.
pub struct Release {
    pub version: String,
    assets: Vec<(String, String)>,
}

pub fn latest_libfpv() -> Result<Release, String> {
    const DOING: &str = "checking the latest libfpv";
    let text = agent()
        .get(LIBFPV_RELEASE)
        .header("Accept", "application/vnd.github+json")
        .call()
        .context(DOING)?
        .body_mut()
        .read_to_string()
        .context(DOING)?;
    let json: serde_json::Value = serde_json::from_str(&text).context(DOING)?;
    let version = json["tag_name"]
        .as_str()
        .ok_or("no tag")
        .context(DOING)?
        .trim_start_matches('v')
        .to_owned();
    let assets = json["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some((
                a["name"].as_str()?.to_owned(),
                a["browser_download_url"].as_str()?.to_owned(),
            ))
        })
        .collect();
    Ok(Release { version, assets })
}

/// Downloads `name` from the release and unpacks it into `dir`.
fn download(release: &Release, name: &str, dir: &Path) -> Result<(), String> {
    let (_, url) = release
        .assets
        .iter()
        .find(|(n, _)| n == name)
        .ok_or_else(|| format!("libfpv {} has no {name}", release.version))?;
    let doing = format!("downloading {name}");
    let zip_path = dir.with_extension("zip");
    let mut response = agent().get(url).call().context(&doing)?;
    let mut reader = response.body_mut().with_config().limit(1 << 30).reader();
    let mut file = std::fs::File::create(&zip_path).context(&doing)?;
    std::io::copy(&mut reader, &mut file).context(&doing)?;
    drop(file);
    let file = std::fs::File::open(&zip_path).context(&doing)?;
    zip::ZipArchive::new(file)
        .and_then(|mut z| z.extract(dir))
        .context(format_args!("unpacking {name}"))
}

/// The first file under `dir` that `wanted` accepts.
fn find_file(dir: &Path, wanted: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, wanted) {
                return Some(found);
            }
        } else if wanted(&path) {
            return Some(path);
        }
    }
    None
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Installs `release` into `libfpv\`: the split build's DLL and the portable runtime (its server, OSD fonts and
/// presets).
pub fn install_libfpv(release: &Release, progress: &dyn Fn(&str)) -> Result<(), String> {
    let v = &release.version;
    let work = paths::home().join("libfpv.tmp");
    fresh_dir(&work)?;
    let result = (|| {
        progress(&format!("Downloading libfpv {v}"));
        let lib = work.join("lib");
        download(release, &format!("libfpv-{v}-win64-split.zip"), &lib)?;
        progress(&format!("Downloading the libfpv {v} runtime"));
        let runtime = work.join("runtime");
        download(
            release,
            &format!("libfpv-runtime-{v}-portable.zip"),
            &runtime,
        )?;
        let named = |name: &'static str| move |p: &Path| p.file_name().is_some_and(|n| n == name);
        let dll = find_file(&lib, &named("libfpv.dll"));
        let server = find_file(&runtime, &|p: &Path| {
            named("libfpv-server.exe")(p)
                && p.parent()
                    .and_then(Path::file_name)
                    .is_some_and(|d| d == v.as_str())
        });
        let (Some(dll), Some(server)) = (dll, server) else {
            return Err(format!("libfpv {v}: unexpected release layout"));
        };
        let out = work.join("libfpv");
        copy_dir(dll.parent().unwrap(), &out)
            .and_then(|()| copy_dir(server.parent().unwrap(), &out))
            .and_then(|()| std::fs::write(out.join("VERSION"), v))
            .context("installing libfpv")?;
        swap(&out, &paths::libfpv())
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// `thpg_fpv --install-libfpv [--force]`: installs the latest libfpv unless it's already there.
pub fn cli_install_libfpv(args: &[String]) -> i32 {
    let force = args.iter().any(|a| a == "--force");
    let release = match latest_libfpv() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if !force && libfpv_version().as_deref() == Some(release.version.as_str()) {
        println!("libfpv {} is already installed.", release.version);
        return 0;
    }
    match install_libfpv(&release, &|line| println!("{line}")) {
        Ok(()) => {
            println!(
                "Installed libfpv {} in {}",
                release.version,
                paths::libfpv().display()
            );
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
