//! libfpv (<https://github.com/hammerill/libfpv>): real Betaflight firmware flying a simulated quad,
//! radio and gamepad input, the drone's sound, and the F8 overlay (radio setup, quads, camera, rates).
//! It is a C library, loaded at startup from `libfpv/libfpv.dll` in `paths::home` (`THPG_LIBFPV` overrides the path),
//! which the launcher (`setup`) downloads with its runtime (`libfpv-server.exe` next to it).
//!
//! This module loads and initialises the library; its submodules hold the bindings (`ffi`), forward
//! keyboard and mouse (`input`), and draw the overlay (`draw`): libfpv hands over Dear ImGui draw
//! lists, which become 2D meshes drawn by a second camera over everything. The Betaflight OSD is
//! drawn the same way, under it (`video`). The drone is in `drone.rs`, the world it hits in `collision.rs`, the sound
//! in `audio.rs`, the video feed in `video`.

pub mod audio;
pub mod collision;
mod draw;
pub mod drone;
mod ffi;
mod input;
pub mod video;

use std::{
    ffi::{CStr, CString, c_char, c_void},
    path::PathBuf,
    sync::OnceLock,
};

use bevy::{input::InputSystems, prelude::*};

pub use draw::{DrawAssets, DrawLayer, OsdLayer};
pub use ffi::*;
// over `bevy::prelude::Material`
pub use ffi::Material;
pub use input::{OverlayInput, forward_input, overlay_key_name, overlay_released};

pub fn plugin(app: &mut App) {
    app.add_plugins((
        collision::plugin,
        drone::plugin,
        audio::plugin,
        video::plugin,
    ))
    .insert_resource(init())
    .init_resource::<OverlayInput>()
    .add_systems(Startup, draw::setup)
    .add_systems(PreUpdate, forward_input.after(InputSystems))
    .add_systems(PostUpdate, draw::draw_overlay)
    .add_systems(
        PostUpdate,
        draw::overlay_camera
            .after(draw::draw_overlay)
            .before(bevy::camera::CameraUpdateSystems),
    )
    .add_systems(Last, terminate.run_if(on_message::<AppExit>));
}

/// Whether libfpv loaded and initialised. Without it the overlay may still show (an "install the
/// runtime" dialog when only `libfpv-server.exe` is missing).
#[derive(Resource)]
pub struct Fpv {
    ready: bool,
}

impl Fpv {
    /// The library, if it's ready to use.
    pub fn api(&self) -> Option<&'static Api> {
        api().filter(|_| self.ready)
    }
}

/// libfpv's data folder (settings, EEPROMs), as passed to init.
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

unsafe extern "C" fn log(_user: *mut c_void, level: i32, message: *const c_char) {
    // SAFETY: libfpv passes a valid C string
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    match level {
        0 => debug!("libfpv: {message}"),
        1 => info!("libfpv: {message}"),
        2 => warn!("libfpv: {message}"),
        _ => error!("libfpv: {message}"),
    }
}

fn load() -> Result<&'static Api, String> {
    let path = std::env::var_os("THPG_LIBFPV")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::paths::libfpv().join("libfpv.dll"));
    let path = std::path::absolute(&path).unwrap_or(path);
    // the DLL finds its runtime (libfpv-server.exe) next to itself
    #[cfg(windows)]
    let lib = unsafe {
        use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library};
        Library::load_with_flags(&path, LOAD_WITH_ALTERED_SEARCH_PATH).map(Into::into)
    };
    #[cfg(not(windows))]
    let lib = unsafe { libloading::Library::new(&path) };
    let lib = lib.map_err(|e| {
        format!(
            "loading {}: {e}. Install it in the launcher",
            path.display()
        )
    })?;
    ffi::bind(Box::leak(Box::new(lib))).map_err(|e| format!("{}: {e}", path.display()))
}

fn init() -> Fpv {
    let api = match load() {
        Ok(api) => api,
        Err(e) => {
            error!("libfpv: {e}");
            return Fpv { ready: false };
        }
    };
    let leak = |s: &str| CString::new(s).unwrap().into_raw() as *const c_char;
    // SAFETY: the config's strings are leaked, so they outlive the library
    let result = unsafe {
        info!(
            "libfpv {}",
            CStr::from_ptr((api.version_string)()).to_string_lossy()
        );
        let mut config: GlobalConfig = std::mem::zeroed();
        (api.global_config_defaults)(&mut config);
        let mut dir = [0 as c_char; 1024];
        if (api.shared_data_dir)(dir.as_mut_ptr(), dir.len() as u32) == 0 {
            let dir = CStr::from_ptr(dir.as_ptr()).to_string_lossy();
            let _ = DATA_DIR.set(dir.as_ref().into());
            config.data_dir = leak(&dir);
        }
        config.coords = (api.coords_preset)(COORDS_Y_UP_RIGHT_HANDED, 1.0);
        config.log = Some(log);
        config.flags |= INIT_VIDEO_FEED;
        config.host_name = c"thpg-fpv".as_ptr();
        config.host_title = c"libfpv for THPG FPV".as_ptr();
        config.host_build = leak(env!("CARGO_PKG_VERSION"));
        (api.global_init)(&config)
    };
    if !check("init", result) {
        return Fpv { ready: false };
    }
    if crate::env::flag("THPG_OVERLAY") {
        unsafe { (api.overlay_set_open)(1) };
    }
    Fpv { ready: true }
}

/// Stops libfpv on exit and ends the process: tearing down the app after it corrupts the heap
/// (STATUS_HEAP_CORRUPTION). Runs after everything else saved on exit (`menu`'s settings).
pub fn terminate(fpv: Res<Fpv>) {
    if let Some(api) = fpv.api() {
        unsafe { (api.global_terminate)() };
        std::process::exit(0);
    }
}
