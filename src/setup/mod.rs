//! Setting up the home folder (`paths`): the map, converted from the player's game, and libfpv, downloaded from
//! the GitHub release pinned in [`LIBFPV_VERSION`] and checked against its hashes. Each is built in a temporary folder beside its place and swapped in when complete,
//! so a failed or cancelled setup never leaves half of one. Used by the launcher and `--install-libfpv`.

pub mod dlss;
pub mod launcher;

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
pub const MAP_VERSION: &str = "26";

/// The libfpv release the app is built and tested against; setup installs exactly this one. To upgrade, try the
/// new release in a dev build (`--install-libfpv --latest`, which prints its hashes), test it, then update the
/// version and both hashes here.
pub const LIBFPV_VERSION: &str = "1.12.1";
const LIBFPV_SPLIT_SHA256: &str =
    "8bc00581a431b7c2701d01b98e2a7ce0202358906f2a7003becd549b13577230";
const LIBFPV_RUNTIME_SHA256: &str =
    "b55e13df9d05dc87843c0e91972b4bc2eafa45d189039abcaffb92c2c6cd2fc6";

/// Whether the game can start: a current map and libfpv.
pub fn ready() -> bool {
    map_state() == MapState::Ready && libfpv_ready()
}

/// Whether the installed libfpv will do.
pub fn libfpv_ready() -> bool {
    libfpv_version().is_some_and(|v| libfpv_accepted(&v))
}

/// The pinned version. Dev builds take any, to test a new release.
pub fn libfpv_accepted(version: &str) -> bool {
    cfg!(feature = "dev") || version == LIBFPV_VERSION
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

/// A libfpv release: its version and downloads.
pub struct Release {
    pub version: String,
    assets: Vec<Asset>,
}

struct Asset {
    name: String,
    url: String,
    /// The download's expected SHA-256, in hex.
    sha256: Option<String>,
}

/// The pinned release ([`LIBFPV_VERSION`]).
pub fn pinned_libfpv() -> Release {
    let v = LIBFPV_VERSION;
    let asset = |name: String, sha256: &str| Asset {
        url: format!("https://github.com/hammerill/libfpv/releases/download/v{v}/{name}"),
        name,
        sha256: Some(sha256.to_owned()),
    };
    Release {
        version: v.to_owned(),
        assets: vec![
            asset(format!("libfpv-{v}-win64-split.zip"), LIBFPV_SPLIT_SHA256),
            asset(
                format!("libfpv-runtime-{v}-portable.zip"),
                LIBFPV_RUNTIME_SHA256,
            ),
        ],
    }
}

/// The latest release, with the hashes GitHub lists for its files, to try before pinning it.
#[cfg(feature = "dev")]
fn latest_libfpv() -> Result<Release, String> {
    const DOING: &str = "checking the latest libfpv";
    let text = agent()
        .get("https://api.github.com/repos/hammerill/libfpv/releases/latest")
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
            Some(Asset {
                name: a["name"].as_str()?.to_owned(),
                url: a["browser_download_url"].as_str()?.to_owned(),
                sha256: a["digest"]
                    .as_str()
                    .and_then(|d| d.strip_prefix("sha256:"))
                    .map(str::to_owned),
            })
        })
        .collect();
    Ok(Release { version, assets })
}

/// Downloads `name` from the release, checks its hash and unpacks it into `dir`.
fn download(release: &Release, name: &str, dir: &Path) -> Result<(), String> {
    use sha2::Digest;
    use std::io::{Read, Write};
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == name)
        .ok_or_else(|| format!("libfpv {} has no {name}", release.version))?;
    let doing = format!("downloading {name}");
    let zip_path = dir.with_extension("zip");
    let mut response = agent().get(&asset.url).call().context(&doing)?;
    let mut reader = response.body_mut().with_config().limit(1 << 30).reader();
    let mut file = std::fs::File::create(&zip_path).context(&doing)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0; 1 << 16];
    loop {
        let n = reader.read(&mut buf).context(&doing)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).context(&doing)?;
    }
    drop(file);
    let hash: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    match &asset.sha256 {
        Some(expected) if !expected.eq_ignore_ascii_case(&hash) => {
            return Err(format!("{name} doesn't match its SHA-256"));
        }
        Some(_) => {}
        None => println!("{name} has no published hash"),
    }
    println!("{name} SHA-256 {hash}");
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

/// `thpg_fpv --install-libfpv [--force] [--latest]`: installs the pinned libfpv unless it's already there.
/// `--latest` (dev builds) installs the latest release instead, to test it before pinning.
pub fn cli_install_libfpv(args: &[String]) -> i32 {
    let force = args.iter().any(|a| a == "--force");
    let release = if args.iter().any(|a| a == "--latest") {
        #[cfg(feature = "dev")]
        match latest_libfpv() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        }
        #[cfg(not(feature = "dev"))]
        {
            eprintln!("--latest is only in dev builds");
            return 1;
        }
    } else {
        pinned_libfpv()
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
