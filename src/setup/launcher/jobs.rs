//! Work the launcher does on other threads: the folder dialog, setup, uninstalling and the desktop shortcut.

use std::{
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

use crate::setup;

/// The threads' results, which the launcher polls.
#[derive(Default)]
pub(super) struct Shared {
    pub picked: Option<PathBuf>,
    picking: bool,
    pub job: Option<Job>,
    /// The shortcut's outcome, once made.
    pub shortcut: Option<Result<(), String>>,
}

/// Setup's or uninstalling's progress.
pub(super) struct Job {
    pub fraction: f32,
    pub line: String,
    /// `Some` when finished.
    pub result: Option<Result<(), String>>,
    /// The message on success.
    pub done: &'static str,
}

/// Reports a job's progress: its fraction and a line about it.
type Progress<'a> = &'a (dyn Fn(f32, &str) + Sync);

/// Runs `work` as the job, first showing the line `first`.
fn start(
    shared: Arc<Mutex<Shared>>,
    first: &str,
    done: &'static str,
    work: impl FnOnce(Progress) -> Result<(), String> + Send + 'static,
) {
    let set = move |fraction: f32, line: &str, result| {
        shared.lock().unwrap().job = Some(Job {
            fraction,
            line: line.to_owned(),
            result,
            done,
        });
    };
    set(0.0, first, None);
    std::thread::spawn(move || {
        let result = work(&|fraction, line| set(fraction, line, None));
        set(1.0, "", Some(result));
    });
}

fn share(done: usize, total: usize) -> f32 {
    done as f32 / total.max(1) as f32
}

/// Deletes the map and libfpv, with progress per file.
pub(super) fn start_uninstall(shared: Arc<Mutex<Shared>>) {
    const DONE: &str = "Uninstalled the map and libfpv. Build to set them up again";
    start(shared, "Uninstalling", DONE, |set| {
        setup::uninstall(&|done, total| {
            set(
                share(done, total),
                &format!("Uninstalling: {done} of {total} files"),
            );
        })
        .map_err(|e| format!("Couldn't uninstall: {e}"))
    });
}

/// Sets up what isn't ready, replacing what's there: libfpv if `libfpv` (first: quick, and it needs the network),
/// then the map if there's a `game` to convert it from.
pub(super) fn start_setup(shared: Arc<Mutex<Shared>>, libfpv: bool, game: Option<PathBuf>) {
    const CONVERTING: &str = "Converting the map";
    let first = if libfpv {
        "Downloading libfpv"
    } else {
        CONVERTING
    };
    start(shared, first, "Built. Ready to play", move |set| {
        if libfpv {
            setup::install_libfpv(&setup::pinned_libfpv(), &|line| set(0.02, line))?;
        }
        let Some(game) = game else {
            return Ok(());
        };
        // the part of the progress bar libfpv's download takes
        let before = if libfpv { 0.15 } else { 0.0 };
        set(before, CONVERTING);
        setup::convert_map(&game, &|done, total, _| {
            set(
                before + (1.0 - before) * share(done, total),
                &format!("{CONVERTING}: {done} of {total} zones"),
            );
        })
    });
}

/// Puts "THPG FPV.lnk" on the desktop.
pub(super) fn create_shortcut(shared: Arc<Mutex<Shared>>) {
    std::thread::spawn(move || {
        let result = write_shortcut();
        shared.lock().unwrap().shortcut = Some(result);
    });
}

/// The shortcut: this exe with `--play`, its icon, started in its folder. Windows' `WScript.Shell` makes it, through a
/// hidden PowerShell; it also finds a desktop moved elsewhere (OneDrive).
fn write_shortcut() -> Result<(), String> {
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
        $l = (New-Object -ComObject WScript.Shell).CreateShortcut(\
        (Join-Path ([Environment]::GetFolderPath('Desktop')) 'THPG FPV.lnk')); \
        $l.TargetPath = $env:THPG_SHORTCUT_EXE; $l.Arguments = '--play'; \
        $l.WorkingDirectory = $env:THPG_SHORTCUT_DIR; $l.IconLocation = $env:THPG_SHORTCUT_EXE + ',0'; \
        $l.Description = 'THPG FPV'; $l.Save()";
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no exe folder")?;
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("THPG_SHORTCUT_EXE", &exe)
        .env("THPG_SHORTCUT_DIR", dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let out = command.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Opens the folder dialog, at `current` if it's there. One at a time.
pub(super) fn browse(shared: Arc<Mutex<Shared>>, current: Option<PathBuf>) {
    if std::mem::replace(&mut shared.lock().unwrap().picking, true) {
        return;
    }
    std::thread::spawn(move || {
        let mut dialog =
            rfd::FileDialog::new().set_title("Tony Hawk's Proving Ground (PS3) game folder");
        if let Some(dir) = current.filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let picked = dialog.pick_folder();
        let mut s = shared.lock().unwrap();
        s.picking = false;
        s.picked = picked;
    });
}
