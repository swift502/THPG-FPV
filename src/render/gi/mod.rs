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
}

// The rest of the bake's inputs. The cache is keyed by their values, so changing one rebakes.
pub const DENOISE_PASSES: u32 = 5;
pub const EMISSIVE_STRENGTH: f32 = 100_000.0;
pub const LOW_EMISSIVE_STRENGTH: f32 = 1_000.0;
/// What a surface a metre from a placed lamp gets.
pub const POINT_LIGHT_STRENGTH: f32 = 20_000.0;
pub const SPOT_LIGHT_STRENGTH: f32 = 30_000.0;
/// The spot lights' cone, degrees across.
pub const SPOT_ANGLE: f32 = 140.0;
/// Lamps are spheres this big, for soft shadows, metres.
pub const LIGHT_RADIUS: f32 = 0.4;
pub const GI_RAYS: [u32; 4] = [256, 512, 1024, 2048];

impl Default for GiSettings {
    fn default() -> Self {
        Self {
            enabled: !crate::env::flag("THPG_NO_GI"),
            rays: GI_RAYS[2],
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
    /// A saved bake is being loaded, as far as is known: its key can only be checked once the atlas is laid out.
    pub loading: bool,
    /// The finished bake is being written to the cache: quitting now loses it.
    pub saving: bool,
}
