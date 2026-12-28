//! The app's WGSL / WESL shaders, embedded in the exe. The lightmapper's compute shaders are plain WGSL:
//! it makes its own pipelines, outside Bevy's.

use bevy::{asset::embedded_asset, prelude::*};

/// The layered material (`render::layers`).
pub const LAYERS: &str = "embedded://thpg_fpv/shaders/layers.wesl";
/// The layered material's prepass and shadow pass: its cut-out.
pub const LAYERS_PREPASS: &str = "embedded://thpg_fpv/shaders/layers_prepass.wesl";
/// Still water (`render::water`).
pub const WATER: &str = "embedded://thpg_fpv/shaders/water.wesl";
/// Sloped water: fountains, falls (`render::water`).
pub const WATER_FLOW: &str = "embedded://thpg_fpv/shaders/water_flow.wesl";
/// The water jets' particles (`render::particles`).
pub const PARTICLES: &str = "embedded://thpg_fpv/shaders/particles.wesl";
/// libfpv's video feed (`fpv::video`).
pub const VIDEO: &str = "embedded://thpg_fpv/shaders/video.wesl";

/// The lightmapper (`render::gi::bake`), after one of the two ways to trace rays below.
pub const LIGHTMAP: &str = include_str!("lightmap.wgsl");
/// Hardware ray queries.
pub const LIGHTMAP_RT: &str = include_str!("lightmap_rt.wgsl");
/// A BVH in a buffer.
pub const LIGHTMAP_BVH: &str = include_str!("lightmap_bvh.wgsl");

pub fn plugin(app: &mut App) {
    embedded_asset!(app, "layers.wesl");
    embedded_asset!(app, "layers_prepass.wesl");
    embedded_asset!(app, "water.wesl");
    embedded_asset!(app, "water_flow.wesl");
    embedded_asset!(app, "particles.wesl");
    embedded_asset!(app, "video.wesl");
}
