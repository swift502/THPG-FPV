//! Surface lightmaps. Build a single atlas from the placed meshes after loading,
//! trace light from the sun, sky and emissive materials on the GPU, then cache the finished HDR image.
//! The live sun and shadow cascades still supply direct light. Baking runs in the background.

mod albedo;
mod atlas;
mod bake;
mod cache;
mod emission;
mod geometry;
mod schedule;
mod tags;
mod trace;

#[cfg(feature = "dev")]
pub(crate) use schedule::Baker;
pub(crate) use tags::{EmissiveMaterials, NoGiOcclusion};

use bevy::{
    prelude::*,
    render::{ExtractSchedule, RenderApp},
};

pub fn plugin(app: &mut App) {
    app.init_resource::<GiSettings>()
        .insert_resource(EmissiveMaterials::load())
        .insert_resource(NoGiOcclusion::load())
        .add_systems(PostUpdate, emission::apply)
        .init_resource::<geometry::Geometry>()
        .init_resource::<schedule::Baker>()
        .init_resource::<GiProgress>()
        .init_resource::<GiSuppressed>()
        .add_observer(geometry::gather_geometry)
        .add_systems(Update, schedule::schedule);
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .init_resource::<bevy::pbr::MapLightmap>()
            .add_systems(ExtractSchedule, schedule::extract);
    }
}

#[derive(Resource, Clone, Copy, PartialEq)]
pub struct GiSettings {
    pub enabled: bool,
    /// Fixed paths per texel, from Low through Ultra.
    pub rays: u32,
    pub denoise_passes: u32,
    pub emissive_strength: f32,
}

pub const MAX_EMISSIVE_STRENGTH: f32 = 100_000.0;
pub const MAX_DENOISE_PASSES: u32 = 5;
pub const GI_RAYS: [u32; 4] = [256, 512, 1024, 2048];

impl Default for GiSettings {
    fn default() -> Self {
        Self {
            enabled: std::env::var_os("THPG_NO_GI").is_none(),
            rays: GI_RAYS[2],
            denoise_passes: 1,
            emissive_strength: 10_000.0,
        }
    }
}

/// Surface reports hide the lightmap until inspection ends.
#[derive(Resource, Default)]
pub struct GiSuppressed(pub bool);

/// How far the full bake is, 0..1, across the atlas.
#[derive(Resource, Default, PartialEq)]
pub struct GiProgress {
    pub fraction: Option<f32>,
}
