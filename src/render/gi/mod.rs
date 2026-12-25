//! Baked GI: one lightmap atlas for the whole map, path traced on the GPU from the sun, the sky, emissive materials and the
//! placed lights (`world::lights`).
//! It holds indirect light and sky visibility; the sun's direct light and shadows stay live. Our `bevy_pbr` patch reads
//! it for every map material.
//!
//! Once the map has loaded, `geometry` collects its meshes (with colours from `albedo`), `atlas` lays them out and gives
//! them lightmap UVs, and `bake` fills the atlas over the ray scene in `trace`. `schedule` runs it all in the background
//! and `cache` keeps the result, under a key made from the `inputs`. `emission` makes the emissive materials glow;
//! `lamps` sorts the placed lights into the grid the shader reads.

mod albedo;
mod atlas;
mod bake;
mod cache;
mod emission;
mod geometry;
mod inputs;
mod lamps;
mod schedule;
mod trace;

use bevy::{
    prelude::*,
    render::{ExtractSchedule, RenderApp},
};

#[cfg(feature = "dev")]
pub use schedule::Baker;

pub fn plugin(app: &mut App) {
    app.init_resource::<GiSettings>()
        .init_resource::<GiSuppressed>()
        .init_resource::<LightsHeld>()
        .init_resource::<GiProgress>()
        .init_resource::<geometry::Geometry>()
        .init_resource::<schedule::Baker>()
        .add_observer(geometry::gather_geometry)
        .add_systems(Update, schedule::schedule)
        .add_systems(PostUpdate, emission::apply);
    app.sub_app_mut(RenderApp)
        .init_resource::<bevy::pbr::MapLightmap>()
        .add_systems(ExtractSchedule, schedule::extract);
}

#[derive(Resource, Clone, Copy, PartialEq)]
pub struct GiSettings {
    pub enabled: bool,
    /// Fixed paths per texel, from Low through Ultra.
    pub rays: u32,
    pub denoise_passes: u32,
    pub emissive_strength: f32,
    pub low_emissive_strength: f32,
    /// The spot lights' cone, degrees across.
    pub spot_angle: f32,
    /// What a surface a metre from a placed lamp gets.
    pub point_light_strength: f32,
    pub spot_light_strength: f32,
    /// Point lights are spheres this big, for soft shadows, metres.
    pub point_light_radius: f32,
}

pub const MAX_EMISSIVE_STRENGTH: f32 = 100_000.0;
pub const MAX_LIGHT_STRENGTH: f32 = 200_000.0;
pub const MAX_LIGHT_RADIUS: f32 = 2.0;
pub const SPOT_ANGLES: std::ops::RangeInclusive<f32> = 20.0..=170.0;
pub const MAX_DENOISE_PASSES: u32 = 5;
pub const GI_RAYS: [u32; 4] = [256, 512, 1024, 2048];

impl Default for GiSettings {
    fn default() -> Self {
        Self {
            enabled: !crate::env::flag("THPG_NO_GI"),
            rays: GI_RAYS[2],
            denoise_passes: 1,
            emissive_strength: 10_000.0,
            low_emissive_strength: 1_000.0,
            spot_angle: 110.0,
            point_light_strength: 40_000.0,
            spot_light_strength: 40_000.0,
            point_light_radius: 0.4,
        }
    }
}

/// The light editor is open: placed lights wait to be baked.
#[derive(Resource, Default, PartialEq)]
pub struct LightsHeld(pub bool);

/// Surface reports hide the lightmap until inspection ends.
#[derive(Resource, Default, PartialEq)]
pub struct GiSuppressed(pub bool);

/// How far the full bake is, 0..1, across the atlas.
#[derive(Resource, Default, PartialEq)]
pub struct GiProgress {
    pub fraction: Option<f32>,
}
