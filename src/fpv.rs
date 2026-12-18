//! libfpv (<https://github.com/hammerill/libfpv>): real Betaflight firmware flying a simulated quad,
//! radio and gamepad input, the drone's sound, and the F8 overlay (radio setup, quads, camera, rates).
//! It is a C library, loaded at startup from `libfpv/libfpv.dll` in `paths::home` (`THPG_LIBFPV` overrides the path),
//! which the launcher (`setup`) downloads with its runtime (`libfpv-server.exe` next to it).
//!
//! This module holds the bindings ([`api`]), initialises the library, forwards keyboard and mouse,
//! and draws the overlay: libfpv hands over Dear ImGui draw lists, which become one 2D mesh (clipped
//! on the CPU) drawn by a second camera over everything. The Betaflight OSD is drawn the same way,
//! under it (`video.rs`). The drone is in `drone.rs`, the sound in `audio.rs`, the video feed in
//! `video.rs`.

use std::{
    collections::HashSet,
    ffi::{CStr, CString, c_char, c_void},
    sync::OnceLock,
};

use bevy::{
    asset::RenderAssetUsages,
    camera::{
        CameraOutputMode,
        visibility::{NoFrustumCulling, RenderLayers},
    },
    core_pipeline::tonemapping::Tonemapping,
    input::{
        ButtonState, InputSystems,
        keyboard::KeyboardInput,
        mouse::{MouseScrollUnit, MouseWheel},
    },
    mesh::PrimitiveTopology,
    prelude::*,
    render::render_resource::{BlendState, Extent3d, TextureDimension, TextureFormat},
    sprite_render::AlphaMode2d,
    window::PrimaryWindow,
};

use crate::{menu::MenuState, report::ReportMode};

pub fn plugin(app: &mut App) {
    app.insert_resource(init())
        .init_resource::<OverlayInput>()
        .add_systems(Startup, setup_overlay)
        .add_systems(PreUpdate, forward_input.after(InputSystems))
        .add_systems(PostUpdate, draw_overlay)
        .add_systems(Last, terminate.run_if(on_message::<AppExit>));
}

pub const ABI_VERSION: u32 = 1;

pub const INIT_VIDEO_FEED: u32 = 1 << 4;
pub const MATERIAL_NO_COLLISION: u32 = 1 << 1;
pub const DRONE_ARMED: u32 = 1 << 0;
pub const DRONE_FAILSAFE: u32 = 1 << 1;
pub const DRONE_CRASHED: u32 = 1 << 2;
pub const TEXTURE_OVERLAY_FONT: u64 = 1;
pub const TEXTURE_OSD_FONT: u64 = 2;
pub const VIDEO_FEED_NOISE: u32 = 1 << 0;
pub const VIDEO_FEED_RESOLUTION: u32 = 1 << 1;
pub const VIDEO_FEED_OSD_IN_SIGNAL: u32 = 1 << 2;
pub const VIDEO_PAL: u32 = 1;
pub const VIDEO_DIGITAL: u32 = 2;
/// `fpv_coords_preset_id`: X right, Y up, -Z forward, as Bevy.
const COORDS_Y_UP_RIGHT_HANDED: i32 = 0;

pub type LogFn = unsafe extern "C" fn(user: *mut c_void, level: i32, message: *const c_char);

/// Opaque `fpv_drone`.
#[repr(C)]
pub struct FpvDrone {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CoordSystem {
    pub right: u32,
    pub up: u32,
    pub forward: u32,
    pub units_per_meter: f32,
}

#[repr(C)]
pub struct GlobalConfig {
    pub struct_size: u32,
    pub data_dir: *const c_char,
    pub coords: CoordSystem,
    pub log: Option<LogFn>,
    pub log_user: *mut c_void,
    pub log_level: i32,
    pub configurator_port: i32,
    pub timing: i32,
    pub sim_rate_hz: f32,
    pub auto_pause_seconds: f32,
    pub flags: u32,
    pub host_name: *const c_char,
    pub host_build: *const c_char,
    pub host_url: *const c_char,
    pub host_title: *const c_char,
}

#[repr(C)]
pub struct Material {
    pub restitution: f32,
    pub friction: f32,
    pub flags: u32,
}

/// `fpv_mesh`: static collision triangles.
#[repr(C)]
pub struct FpvMesh {
    pub positions: *const f32,
    pub vertex_count: u32,
    pub vertex_stride: u32,
    pub indices: *const u32,
    pub triangle_count: u32,
    pub materials: *const u8,
    pub material: u8,
}

#[repr(C)]
pub struct DroneDesc {
    pub struct_size: u32,
    pub preset: *const c_char,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub pilot_position: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FpvCamera {
    pub position: [f32; 3],
    /// x, y, z, w; maps local -Z to `forward`, like a Bevy camera.
    pub rotation: [f32; 4],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub fov_y_degrees: f32,
    pub aspect_hint: f32,
    pub near_plane: f32,
    pub distortion_k1: f32,
    pub distortion_k2: f32,
    pub distortion_zoom: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MotorState {
    pub rpm: f32,
    pub thrust_newton: f32,
    pub current_amp: f32,
    pub temperature_c: f32,
    pub command: f32,
    pub prop_damage: f32,
    pub position: [f32; 3],
    pub spin_direction: f32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BatteryState {
    pub voltage: f32,
    pub cell_voltage: f32,
    pub current_amp: f32,
    pub mah_drawn: f32,
    pub capacity_mah: f32,
    pub cell_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VideoState {
    pub noise: f32,
    pub breakup: f32,
    pub signal_strength: f32,
    pub is_digital: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Impact {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub speed: f32,
    pub impulse: f32,
    pub material: u8,
    pub object_id: u32,
    pub motor_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VideoFeed {
    pub flags: u32,
    pub system: u32,
    pub picture_aspect: f32,
    pub raster_width: u32,
    pub raster_height: u32,
    pub luma_cycles: f32,
    pub chroma_cycles: f32,
    pub subcarrier_cycles: f32,
    pub sharpening: f32,
    pub field: u32,
    pub field_parity: u32,
    pub roll: f32,
    pub seed: f32,
    pub interference: [f32; 4],
    pub block_errors: f32,
    pub softness: f32,
    pub frozen: u32,
    pub rssi_dbm: f32,
    pub cnr_db: f32,
    pub osd_style: u32,
    pub line_count: u32,
    pub lines: [u8; 320 * 8],
    pub chroma_boost: f32,
    pub chroma_tint: [f32; 2],
    pub hue_sweep: f32,
    pub display_aspect: f32,
    pub osd_rows: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Ghost {
    pub active: u32,
    pub flags: u32,
    pub time: f64,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    pub motor_rpm: [f32; 4],
    pub motor_position: [[f32; 3]; 4],
    pub prop_damage: [f32; 4],
}

/// `fpv_frame`: the drone's state after a tick.
#[repr(C)]
pub struct Frame {
    pub struct_size: u32,
    pub sim_time: f64,
    pub flags: u32,
    pub arming_disable_flags: u32,
    pub arming_disable_text: [c_char; 96],
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub speed_kmh: f32,
    pub altitude: f32,
    pub camera: FpvCamera,
    pub chase_camera: FpvCamera,
    pub los_camera: FpvCamera,
    pub motors: [MotorState; 4],
    pub battery: BatteryState,
    pub video: VideoState,
    pub impact_count: u32,
    pub impacts: [Impact; 16],
    pub osd: [u8; 16 * 30],
    pub osd_revision: u32,
    pub channels: [f32; 10],
    pub wind: [f32; 3],
    pub portal_passes: u32,
    pub last_portal: i32,
    pub cargo_flags: u32,
    pub cargo_position: [f32; 3],
    pub cargo_velocity: [f32; 3],
    pub video_feed: VideoFeed,
    pub replay_time: f64,
    pub camera_kind: u32,
    pub reserved: FpvCamera,
    pub ghost: Ghost,
}

impl Frame {
    pub fn new() -> Box<Self> {
        // SAFETY: plain old data; all zeros is valid
        let mut frame: Box<Self> = unsafe { Box::new_zeroed().assume_init() };
        frame.struct_size = size_of::<Self>() as u32;
        frame
    }
}

#[repr(C)]
pub struct InputStatus {
    pub struct_size: u32,
    /// 0 none, 1 radio, 2 gamepad, 3 keyboard, 4 host
    pub source: i32,
    pub device_name: [c_char; 128],
    pub needs_setup: i32,
    pub device_count: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DrawVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: u32,
}

#[repr(C)]
pub struct DrawCmd {
    pub clip_rect: [f32; 4],
    pub texture_id: u64,
    pub index_offset: u32,
    pub index_count: u32,
    pub vertex_offset: u32,
}

#[repr(C)]
pub struct DrawList {
    pub vertices: *const DrawVertex,
    pub vertex_count: u32,
    pub indices: *const u32,
    pub index_count: u32,
    pub commands: *const DrawCmd,
    pub command_count: u32,
}

#[repr(C)]
pub struct DrawData {
    pub display_size: [f32; 2],
    pub list_count: u32,
    pub lists: *const DrawList,
    pub total_vertex_count: u32,
    pub total_index_count: u32,
}

#[repr(C)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub rgba: *const u8,
    pub revision: u32,
}

// Checked against libfpv.h 1.9.1 (x64) with clang.
const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<GlobalConfig>() == 104);
    assert!(offset_of!(GlobalConfig, flags) == 68);
    assert!(size_of::<FpvMesh>() == 48);
    assert!(size_of::<DroneDesc>() == 56);
    assert!(size_of::<FpvCamera>() == 88);
    assert!(size_of::<MotorState>() == 44);
    assert!(size_of::<Impact>() == 44);
    assert!(size_of::<VideoFeed>() == 2680);
    assert!(size_of::<Ghost>() == 136);
    assert!(size_of::<Frame>() == 4864);
    assert!(offset_of!(Frame, position) == 120);
    assert!(offset_of!(Frame, speed_kmh) == 172);
    assert!(offset_of!(Frame, camera) == 180);
    assert!(offset_of!(Frame, battery) == 620);
    assert!(offset_of!(Frame, osd) == 1368);
    assert!(offset_of!(Frame, video_feed) == 1940);
    assert!(offset_of!(Frame, replay_time) == 4624);
    assert!(offset_of!(Frame, ghost) == 4728);
    assert!(size_of::<InputStatus>() == 144);
    assert!(size_of::<DrawVertex>() == 20);
    assert!(size_of::<DrawCmd>() == 40);
    assert!(size_of::<DrawList>() == 48);
    assert!(size_of::<DrawData>() == 32);
    assert!(size_of::<Texture>() == 24);
};

/// The libfpv functions used here, each named without its `fpv_` prefix.
macro_rules! api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Api {
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Api {
            unsafe fn load(lib: &'static libloading::Library) -> Result<Self, libloading::Error> {
                Ok(Self {
                    $($name: *unsafe { lib.get(concat!("fpv_", stringify!($name), "\0").as_bytes())? },)*
                })
            }
        }
    };
}

api! {
    abi_version: fn() -> u32;
    version_string: fn() -> *const c_char;
    result_string: fn(i32) -> *const c_char;
    last_error: fn() -> *const c_char;
    global_config_defaults: fn(*mut GlobalConfig);
    coords_preset: fn(i32, f32) -> CoordSystem;
    shared_data_dir: fn(*mut c_char, u32) -> i32;
    global_init: fn(*const GlobalConfig) -> i32;
    global_terminate: fn();
    material_set: fn(u8, *const Material) -> i32;
    static_surfaces_load: fn(*const FpvMesh, u32) -> i32;
    drone_desc_defaults: fn(*mut DroneDesc);
    drone_create: fn(*const DroneDesc, *mut *mut FpvDrone) -> i32;
    drone_reset: fn(*mut FpvDrone, *const f32, *const f32) -> i32;
    drone_repair: fn(*mut FpvDrone) -> i32;
    drone_set_pilot_position: fn(*mut FpvDrone, *const f32) -> i32;
    drone_tick: fn(*mut FpvDrone, f32, *mut Frame) -> i32;
    set_paused: fn(i32);
    input_get_status: fn(*mut InputStatus) -> i32;
    input_key: fn(i32, i32);
    texture_get: fn(u64, *mut Texture) -> i32;
    overlay_set_open: fn(i32);
    overlay_is_open: fn() -> i32;
    overlay_wants_input: fn() -> i32;
    overlay_set_display: fn(f32, f32, f32);
    overlay_mouse_move: fn(f32, f32);
    overlay_mouse_button: fn(i32, i32);
    overlay_mouse_wheel: fn(f32, f32);
    overlay_text: fn(*const c_char);
    overlay_render: fn(f32) -> *const DrawData;
    osd_draw_data: fn(*const Frame, f32, f32, i32) -> *const DrawData;
    osd_render_rgba: fn(*const Frame, *mut u8, u32, u32, u32, i32) -> i32;
    audio_configure: fn(u32, u32) -> i32;
    audio_read: fn(*mut f32, u32) -> u32;
}

static API: OnceLock<Api> = OnceLock::new();

/// The loaded library, if it loaded. Its functions are thread-safe.
pub fn api() -> Option<&'static Api> {
    API.get()
}

/// Logs a failed call with libfpv's reason; returns whether `result` is success.
pub fn check(what: &str, result: i32) -> bool {
    if result == 0 {
        return true;
    }
    if let Some(api) = api() {
        // SAFETY: both return static or thread-local C strings
        let (name, detail) = unsafe {
            (
                CStr::from_ptr((api.result_string)(result)).to_string_lossy(),
                CStr::from_ptr((api.last_error)()).to_string_lossy(),
            )
        };
        error!("libfpv {what}: {name} ({detail})");
    }
    false
}

/// Whether libfpv loaded and initialised. Without it the overlay may still show (an "install the
/// runtime" dialog when only `libfpv-server.exe` is missing).
#[derive(Resource)]
pub struct Fpv {
    pub ready: bool,
    pub error: Option<String>,
}

/// The overlay's state at the start of the frame, before this frame's input reached it.
#[derive(Resource, Default)]
pub struct OverlayInput {
    pub wants_input: bool,
    pub open: bool,
}

/// libfpv's data folder (settings, EEPROMs), as passed to init.
static DATA_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The key that opens the overlay, as players bind it in the overlay: libfpv has no getter, so it
/// is read from `overlayToggleKey` in its settings.json. F8 when unset.
pub fn overlay_key_name() -> String {
    let path = DATA_DIR
        .get()
        .cloned()
        .or_else(|| std::env::var_os("APPDATA").map(|d| std::path::Path::new(&d).join("libfpv")))
        .map(|d| d.join("settings.json"));
    let key = path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("overlayToggleKey")?.as_i64())
        .unwrap_or(280) as i32;
    key_name(key)
}

/// A `fpv_key` code's label.
fn key_name(key: i32) -> String {
    const NAMED: [&str; 17] = [
        "Left",
        "Right",
        "Up",
        "Down",
        "Page Up",
        "Page Down",
        "Home",
        "End",
        "Insert",
        "Delete",
        "Backspace",
        "Left Shift",
        "Right Shift",
        "Left Ctrl",
        "Right Ctrl",
        "Left Alt",
        "Right Alt",
    ];
    match key {
        9 => "Tab".into(),
        13 => "Enter".into(),
        27 => "Esc".into(),
        32 => "Space".into(),
        48..=57 | 65..=90 => char::from(key as u8).to_string(),
        256..=272 => NAMED[(key - 256) as usize].into(),
        273..=284 => format!("F{}", key - 272),
        _ => "F8".into(),
    }
}

/// Run condition: the overlay doesn't take the keyboard and mouse.
pub fn overlay_released(overlay: Res<OverlayInput>) -> bool {
    !overlay.wants_input
}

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
        .map(std::path::PathBuf::from)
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
    let lib: &'static libloading::Library = Box::leak(Box::new(lib));
    let api = unsafe { Api::load(lib) }.map_err(|e| format!("{}: {e}", path.display()))?;
    let abi = unsafe { (api.abi_version)() };
    if abi != ABI_VERSION {
        return Err(format!(
            "{} has ABI version {abi}, this build wants {ABI_VERSION}",
            path.display()
        ));
    }
    Ok(API.get_or_init(|| api))
}

fn init() -> Fpv {
    let api = match load() {
        Ok(api) => api,
        Err(e) => {
            error!("libfpv: {e}");
            return Fpv {
                ready: false,
                error: Some(e),
            };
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
        return Fpv {
            ready: false,
            error: Some("libfpv failed to start, see the log and F8".into()),
        };
    }
    unsafe {
        check("audio", (api.audio_configure)(44100, 2));
        if std::env::var("THPG_OVERLAY").is_ok() {
            (api.overlay_set_open)(1);
        }
    }
    Fpv {
        ready: true,
        error: None,
    }
}

fn terminate(fpv: Res<Fpv>) {
    if fpv.ready
        && let Some(api) = api()
    {
        unsafe { (api.global_terminate)() };
    }
}

/// Our own keys, kept from libfpv while it doesn't have the keyboard.
const OWN_KEYS: [KeyCode; 3] = [KeyCode::Escape, KeyCode::Space, KeyCode::KeyR];

/// `fpv_key`: letters and digits by physical position, as uppercase ASCII.
fn key_code(key: KeyCode) -> Option<i32> {
    use KeyCode as K;
    let letters = [
        K::KeyA,
        K::KeyB,
        K::KeyC,
        K::KeyD,
        K::KeyE,
        K::KeyF,
        K::KeyG,
        K::KeyH,
        K::KeyI,
        K::KeyJ,
        K::KeyK,
        K::KeyL,
        K::KeyM,
        K::KeyN,
        K::KeyO,
        K::KeyP,
        K::KeyQ,
        K::KeyR,
        K::KeyS,
        K::KeyT,
        K::KeyU,
        K::KeyV,
        K::KeyW,
        K::KeyX,
        K::KeyY,
        K::KeyZ,
    ];
    let digits = [
        K::Digit0,
        K::Digit1,
        K::Digit2,
        K::Digit3,
        K::Digit4,
        K::Digit5,
        K::Digit6,
        K::Digit7,
        K::Digit8,
        K::Digit9,
    ];
    let f_keys = [
        K::F1,
        K::F2,
        K::F3,
        K::F4,
        K::F5,
        K::F6,
        K::F7,
        K::F8,
        K::F9,
        K::F10,
        K::F11,
        K::F12,
    ];
    if let Some(i) = letters.iter().position(|&k| k == key) {
        return Some('A' as i32 + i as i32);
    }
    if let Some(i) = digits.iter().position(|&k| k == key) {
        return Some('0' as i32 + i as i32);
    }
    if let Some(i) = f_keys.iter().position(|&k| k == key) {
        return Some(273 + i as i32);
    }
    Some(match key {
        K::Tab => 9,
        K::Enter | K::NumpadEnter => 13,
        K::Escape => 27,
        K::Space => 32,
        K::ArrowLeft => 256,
        K::ArrowRight => 257,
        K::ArrowUp => 258,
        K::ArrowDown => 259,
        K::PageUp => 260,
        K::PageDown => 261,
        K::Home => 262,
        K::End => 263,
        K::Insert => 264,
        K::Delete => 265,
        K::Backspace => 266,
        K::ShiftLeft => 267,
        K::ShiftRight => 268,
        K::ControlLeft => 269,
        K::ControlRight => 270,
        K::AltLeft => 271,
        K::AltRight => 272,
        _ => return None,
    })
}

/// Keyboard and mouse to libfpv. Everything goes while the overlay has the input; otherwise every
/// key but [`OWN_KEYS`], and nothing while the pause menu is open or a report note is typed.
#[allow(clippy::too_many_arguments)]
pub fn forward_input(
    mut overlay: ResMut<OverlayInput>,
    mut keys: MessageReader<KeyboardInput>,
    mut wheel: MessageReader<MouseWheel>,
    buttons: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    menu: Res<State<MenuState>>,
    report: Res<ReportMode>,
    mut down: Local<HashSet<i32>>,
) {
    let Some(api) = api() else {
        keys.clear();
        wheel.clear();
        return;
    };
    // SAFETY: all calls below take plain values or valid C strings
    unsafe {
        overlay.wants_input = (api.overlay_wants_input)() != 0;
        overlay.open = (api.overlay_is_open)() != 0;
        let capture = overlay.wants_input;
        let game = *menu.get() == MenuState::Closed && crate::report::not_typing(report);

        (api.overlay_set_display)(window.width(), window.height(), window.scale_factor());
        if !window.focused {
            for key in down.drain() {
                (api.input_key)(key, 0);
            }
        }
        for event in keys.read() {
            let Some(key) = key_code(event.key_code) else {
                continue;
            };
            match event.state {
                ButtonState::Pressed if !event.repeat => {
                    let forward = window.focused
                        && (capture || (game && !OWN_KEYS.contains(&event.key_code)));
                    if forward && down.insert(key) {
                        (api.input_key)(key, 1);
                    }
                }
                ButtonState::Released => {
                    if down.remove(&key) {
                        (api.input_key)(key, 0);
                    }
                }
                _ => {}
            }
            if capture
                && event.state == ButtonState::Pressed
                && let Some(text) = &event.text
                && !text.chars().any(char::is_control)
                && let Ok(text) = CString::new(text.as_str())
            {
                (api.overlay_text)(text.as_ptr());
            }
        }

        if let Some(cursor) = window.cursor_position() {
            (api.overlay_mouse_move)(cursor.x, cursor.y);
        }
        for (button, index) in [
            (MouseButton::Left, 0),
            (MouseButton::Right, 1),
            (MouseButton::Middle, 2),
        ] {
            if buttons.just_pressed(button) {
                (api.overlay_mouse_button)(index, 1);
            }
            if buttons.just_released(button) {
                (api.overlay_mouse_button)(index, 0);
            }
        }
        for event in wheel.read() {
            let lines = match event.unit {
                MouseScrollUnit::Line => 1.0,
                MouseScrollUnit::Pixel => 1.0 / 100.0,
            };
            (api.overlay_mouse_wheel)(event.x * lines, event.y * lines);
        }
    }
}

const OVERLAY_LAYER: usize = 1;

/// A mesh of libfpv draw data on the overlay camera, textured with one of its textures.
#[derive(Component)]
pub struct DrawLayer {
    texture_id: u64,
    mesh: Handle<Mesh>,
    texture: Handle<Image>,
    material: Handle<ColorMaterial>,
    revision: Option<u32>,
}

/// The F8 overlay's layer.
#[derive(Component)]
struct OverlayLayer;

/// The Betaflight OSD's layer, under the overlay; drawn by `video.rs`.
#[derive(Component)]
pub struct OsdLayer;

fn setup_overlay(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    // over the 3D camera, its UI and its post effects; its own transparent image is blended in
    // (premultiplied: the overlay draws onto a cleared transparent target)
    commands.spawn((
        Camera2d,
        Camera {
            order: 1,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            ..default()
        },
        Msaa::Off,
        Tonemapping::None,
        RenderLayers::layer(OVERLAY_LAYER),
    ));
    let mut layer = |texture_id: u64, z: f32| {
        let texture = images.add(Image::default());
        let mesh = meshes.add(layer_mesh(
            vec![[0.0; 3]; 3],
            vec![[0.0; 2]; 3],
            vec![[0.0; 4]; 3],
        ));
        let material = materials.add(ColorMaterial {
            texture: Some(texture.clone()),
            alpha_mode: AlphaMode2d::Blend,
            ..default()
        });
        (
            DrawLayer {
                texture_id,
                mesh: mesh.clone(),
                texture,
                material: material.clone(),
                revision: None,
            },
            Mesh2d(mesh),
            MeshMaterial2d(material),
            RenderLayers::layer(OVERLAY_LAYER),
            NoFrustumCulling,
            Visibility::Hidden,
            Transform::from_xyz(0.0, 0.0, z),
        )
    };
    let osd = layer(TEXTURE_OSD_FONT, -1.0);
    commands.spawn((OsdLayer, osd));
    let overlay = layer(TEXTURE_OVERLAY_FONT, 0.0);
    commands.spawn((OverlayLayer, overlay));
}

fn layer_mesh(positions: Vec<[f32; 3]>, uvs: Vec<[f32; 2]>, colors: Vec<[f32; 4]>) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
}

/// A draw vertex during clipping: window points, top-left origin; linear colour.
#[derive(Clone, Copy)]
struct ClipVertex {
    pos: Vec2,
    uv: Vec2,
    color: Vec4,
}

impl ClipVertex {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            pos: self.pos.lerp(other.pos, t),
            uv: self.uv.lerp(other.uv, t),
            color: self.color.lerp(other.color, t),
        }
    }
}

/// Sutherland-Hodgman against an axis-aligned rectangle.
fn clip_polygon(
    polygon: &mut Vec<ClipVertex>,
    scratch: &mut Vec<ClipVertex>,
    min: Vec2,
    max: Vec2,
) {
    // each edge: the distance inside it
    let edges: [&dyn Fn(Vec2) -> f32; 4] =
        [&|p| p.x - min.x, &|p| max.x - p.x, &|p| p.y - min.y, &|p| {
            max.y - p.y
        }];
    for inside in edges {
        scratch.clear();
        for i in 0..polygon.len() {
            let a = polygon[i];
            let b = polygon[(i + 1) % polygon.len()];
            let (da, db) = (inside(a.pos), inside(b.pos));
            if da >= 0.0 {
                scratch.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                scratch.push(a.lerp(b, da / (da - db)));
            }
        }
        std::mem::swap(polygon, scratch);
        if polygon.is_empty() {
            return;
        }
    }
}

/// One of libfpv's textures: width, height, revision and RGBA pixels. The pixels stay valid until
/// the next call for the same id.
pub fn texture(api: &Api, id: u64) -> Option<(u32, u32, u32, &'static [u8])> {
    let mut texture = Texture {
        width: 0,
        height: 0,
        rgba: std::ptr::null(),
        revision: 0,
    };
    // SAFETY: libfpv fills the struct; the pixels are its own buffer
    let ok = unsafe { (api.texture_get)(id, &mut texture) } == 0 && !texture.rgba.is_null();
    if !ok {
        return None;
    }
    let len = (texture.width * texture.height * 4) as usize;
    let pixels = unsafe { std::slice::from_raw_parts(texture.rgba, len) };
    Some((texture.width, texture.height, texture.revision, pixels))
}

/// One of libfpv's textures as an image, when it has changed since `revision`.
fn texture_if_changed(api: &Api, id: u64, revision: Option<u32>) -> Option<(u32, Image)> {
    let (width, height, rev, pixels) = texture(api, id)?;
    if revision == Some(rev) {
        return None;
    }
    let image = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels.to_vec(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    Some((rev, image))
}

/// Turns libfpv draw data into the layer's mesh, or hides it when there is nothing to draw.
/// `window` is the window's size in points, which the draw data's positions are in.
pub fn draw_layer(
    api: &Api,
    data: Option<&DrawData>,
    window: Vec2,
    layer: &mut DrawLayer,
    visibility: &mut Visibility,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    materials: &mut Assets<ColorMaterial>,
) {
    let Some(data) = data.filter(|d| d.total_index_count > 0) else {
        if *visibility != Visibility::Hidden {
            *visibility = Visibility::Hidden;
        }
        return;
    };
    if let Some((revision, image)) = texture_if_changed(api, layer.texture_id, layer.revision) {
        layer.revision = Some(revision);
        // a new image, not replaced in place: Bevy's material keeps (and mixes up) replaced ones
        layer.texture = images.add(image);
        if let Some(mut material) = materials.get_mut(&layer.material) {
            material.texture = Some(layer.texture.clone());
        }
    }

    static SRGB_TO_LINEAR: OnceLock<Vec<f32>> = OnceLock::new();
    let srgb_to_linear = SRGB_TO_LINEAR.get_or_init(|| {
        (0..=255)
            .map(|v| Color::srgb_u8(v, 0, 0).to_linear().red)
            .collect()
    });
    let color = |c: u32| {
        let channel = |shift: u32| ((c >> shift) & 0xff) as usize;
        Vec4::new(
            srgb_to_linear[channel(0)],
            srgb_to_linear[channel(8)],
            srgb_to_linear[channel(16)],
            channel(24) as f32 / 255.0,
        )
    };

    // window points, top-left origin, to the 2D camera's units: centred, y up
    let half = window * 0.5;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    let mut push = |v: ClipVertex| {
        positions.push([v.pos.x - half.x, half.y - v.pos.y, 0.0]);
        uvs.push(v.uv.to_array());
        colors.push(v.color.to_array());
    };
    let mut polygon = Vec::with_capacity(8);
    let mut scratch = Vec::with_capacity(8);

    // SAFETY: counts and pointers come from libfpv and describe its own buffers
    let lists = unsafe { std::slice::from_raw_parts(data.lists, data.list_count as usize) };
    for list in lists {
        let (vertices, indices, commands) = unsafe {
            (
                std::slice::from_raw_parts(list.vertices, list.vertex_count as usize),
                std::slice::from_raw_parts(list.indices, list.index_count as usize),
                std::slice::from_raw_parts(list.commands, list.command_count as usize),
            )
        };
        for command in commands {
            if command.texture_id != layer.texture_id {
                continue;
            }
            let [x1, y1, x2, y2] = command.clip_rect;
            let (min, max) = (Vec2::new(x1, y1), Vec2::new(x2, y2));
            if min.x >= max.x || min.y >= max.y {
                continue;
            }
            let start = command.index_offset as usize;
            let end = (start + command.index_count as usize).min(indices.len());
            for triangle in indices[start..end].chunks_exact(3) {
                let vertex = |i: u32| {
                    let v = vertices[(i + command.vertex_offset) as usize];
                    ClipVertex {
                        pos: Vec2::from(v.pos),
                        uv: Vec2::from(v.uv),
                        color: color(v.color),
                    }
                };
                let [a, b, c] = [
                    vertex(triangle[0]),
                    vertex(triangle[1]),
                    vertex(triangle[2]),
                ];
                let inside = |v: &ClipVertex| v.pos.cmpge(min).all() && v.pos.cmple(max).all();
                if inside(&a) && inside(&b) && inside(&c) {
                    push(a);
                    push(b);
                    push(c);
                    continue;
                }
                let lo = a.pos.min(b.pos).min(c.pos);
                let hi = a.pos.max(b.pos).max(c.pos);
                if lo.cmpge(max).any() || hi.cmple(min).any() {
                    continue;
                }
                polygon.clear();
                polygon.extend([a, b, c]);
                clip_polygon(&mut polygon, &mut scratch, min, max);
                for i in 1..polygon.len().saturating_sub(1) {
                    push(polygon[0]);
                    push(polygon[i]);
                    push(polygon[i + 1]);
                }
            }
        }
    }

    if positions.is_empty() {
        if *visibility != Visibility::Hidden {
            *visibility = Visibility::Hidden;
        }
        return;
    }
    let _ = meshes.insert(&layer.mesh, layer_mesh(positions, uvs, colors));
    if *visibility != Visibility::Inherited {
        *visibility = Visibility::Inherited;
    }
}

/// Builds this frame's overlay.
fn draw_overlay(
    time: Res<Time<Real>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    window: Single<&Window, With<PrimaryWindow>>,
    layer: Single<(&mut DrawLayer, &mut Visibility), With<OverlayLayer>>,
) {
    let Some(api) = api() else { return };
    let (mut layer, mut visibility) = layer.into_inner();
    // SAFETY: the draw data stays valid until the next call
    let data = unsafe { (api.overlay_render)(time.delta_secs()).as_ref() };
    draw_layer(
        api,
        data,
        window.size(),
        &mut layer,
        &mut visibility,
        &mut meshes,
        &mut images,
        &mut materials,
    );
}
