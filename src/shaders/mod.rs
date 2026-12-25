//! The app's WGSL / WESL shaders, embedded in the exe. The lightmapper includes its raw compute shaders directly.

use bevy::{asset::embedded_asset, prelude::*};

/// The layered material (`render::layers`).
pub const LAYERS: &str = "embedded://thpg_fpv/shaders/layers.wesl";
/// The layered material's prepass and shadow pass: its cut-out.
pub const LAYERS_PREPASS: &str = "embedded://thpg_fpv/shaders/layers_prepass.wesl";
/// Still water (`render::water`).
pub const WATER: &str = "embedded://thpg_fpv/shaders/water.wesl";
/// Sloped water: fountains, falls (`render::water`).
pub const WATER_FLOW: &str = "embedded://thpg_fpv/shaders/water_flow.wesl";
/// libfpv's video feed (`fpv::video`).
pub const VIDEO: &str = "embedded://thpg_fpv/shaders/video.wesl";

pub fn plugin(app: &mut App) {
    embedded_asset!(app, "layers.wesl");
    embedded_asset!(app, "layers_prepass.wesl");
    embedded_asset!(app, "water.wesl");
    embedded_asset!(app, "water_flow.wesl");
    embedded_asset!(app, "video.wesl");
}
