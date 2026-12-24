//! libfpv's C ABI (`libfpv.h`, ABI 1): the structs and constants used here, and the functions,
//! loaded at runtime into [`Api`].

use std::{
    ffi::{CStr, c_char, c_void},
    sync::OnceLock,
};

use bevy::log::error;

pub const ABI_VERSION: u32 = 1;

pub const INIT_VIDEO_FEED: u32 = 1 << 4;
pub const DRONE_REPLAY: u32 = 1 << 13;
pub const MATERIAL_NO_COLLISION: u32 = 1 << 1;
pub const TEXTURE_OVERLAY_FONT: u64 = 1;
pub const TEXTURE_OSD_FONT: u64 = 2;
pub const VIDEO_FEED_NOISE: u32 = 1 << 0;
pub const VIDEO_FEED_RESOLUTION: u32 = 1 << 1;
pub const VIDEO_FEED_OSD_IN_SIGNAL: u32 = 1 << 2;
pub const VIDEO_PAL: u32 = 1;
pub const VIDEO_DIGITAL: u32 = 2;
/// `fpv_coords_preset_id`: X right, Y up, -Z forward, as Bevy.
pub const COORDS_Y_UP_RIGHT_HANDED: i32 = 0;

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
pub struct Portal {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub half_width: f32,
    pub half_height: f32,
}

/// fpv_portal_link is two consecutive portals.
pub type PortalLink = [Portal; 2];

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
    // libfpv returns its full struct_size. The next tick reuses this buffer.
    pub osd_canvas_cols: u32,
    pub osd_canvas_rows: u32,
    pub osd_canvas: [u8; 60 * 22],
    pub video_link_warning: u32,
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

// libfpv.h 1.12.1 (x64).
const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<GlobalConfig>() == 104);
    assert!(offset_of!(GlobalConfig, flags) == 68);
    assert!(size_of::<PortalLink>() == 72);
    assert!(size_of::<FpvMesh>() == 48);
    assert!(size_of::<DroneDesc>() == 56);
    assert!(size_of::<FpvCamera>() == 88);
    assert!(size_of::<MotorState>() == 44);
    assert!(size_of::<Impact>() == 44);
    assert!(size_of::<VideoFeed>() == 2680);
    assert!(size_of::<Ghost>() == 136);
    assert!(size_of::<Frame>() == 6200);
    assert!(offset_of!(Frame, position) == 120);
    assert!(offset_of!(Frame, speed_kmh) == 172);
    assert!(offset_of!(Frame, camera) == 180);
    assert!(offset_of!(Frame, battery) == 620);
    assert!(offset_of!(Frame, osd) == 1368);
    assert!(offset_of!(Frame, portal_passes) == 1904);
    assert!(offset_of!(Frame, video_feed) == 1940);
    assert!(offset_of!(Frame, replay_time) == 4624);
    assert!(offset_of!(Frame, ghost) == 4728);
    assert!(offset_of!(Frame, osd_canvas_cols) == 4864);
    assert!(offset_of!(Frame, video_link_warning) == 6192);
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
    portals_set: fn(*const PortalLink, u32) -> i32;
    static_surfaces_load: fn(*const FpvMesh, u32) -> i32;
    drone_desc_defaults: fn(*mut DroneDesc);
    drone_create: fn(*const DroneDesc, *mut *mut FpvDrone) -> i32;
    drone_reset: fn(*mut FpvDrone, *const f32, *const f32) -> i32;
    drone_push: fn(*mut FpvDrone, *const f32, i32) -> i32;
    drone_repair: fn(*mut FpvDrone) -> i32;
    drone_set_pilot_position: fn(*mut FpvDrone, *const f32) -> i32;
    drone_tick: fn(*mut FpvDrone, f32, *mut Frame) -> i32;
    set_paused: fn(i32);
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

/// Takes libfpv's functions from `lib`, if its ABI version matches.
pub(super) fn bind(lib: &'static libloading::Library) -> Result<&'static Api, String> {
    let api = unsafe { Api::load(lib) }.map_err(|e| e.to_string())?;
    let abi = unsafe { (api.abi_version)() };
    if abi != ABI_VERSION {
        return Err(format!("ABI version {abi}, this build wants {ABI_VERSION}"));
    }
    Ok(API.get_or_init(|| api))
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

/// One of libfpv's textures, RGBA.
pub struct TexturePixels {
    pub width: u32,
    pub height: u32,
    pub revision: u32,
    /// libfpv's own buffer, valid until the next [`texture`] call for the same id.
    pub rgba: &'static [u8],
}

/// One of libfpv's textures (`TEXTURE_*`), if it has it.
pub fn texture(api: &Api, id: u64) -> Option<TexturePixels> {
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
    Some(TexturePixels {
        width: texture.width,
        height: texture.height,
        revision: texture.revision,
        rgba: unsafe { std::slice::from_raw_parts(texture.rgba, len) },
    })
}
