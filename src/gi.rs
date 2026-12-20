//! Baked global illumination: light probes ray traced on the CPU against the
//! world's triangles, fed to one [`IrradianceVolume`](bevy::light::IrradianceVolume) covering the whole map.
//! It replaces the environment map's diffuse light, so enclosed spaces go dark
//! and sunlit surfaces bounce their colour onto their surroundings.
//!
//! The probes live in world space, in bricks of 4?. Only bricks with a probe
//! that lights some surface (full detail or LOD shell) are kept and baked:
//! about 3% of the map's volume. A quick low-detail pass fills them first; then bricks bake at full detail nearest the camera first,
//! and keep baking in the background until the whole map is done. Once a brick
//! is baked it stays put until the lighting changes, so nothing pops while you
//! fly. When the sun settles after a change, every brick goes stale but keeps
//! its old light until its rebake replaces it, again nearest first. Light
//! bouncing off surfaces comes from the volume itself: the map is baked in
//! [`GiSettings::bounces`] + 1 passes, the first without bounces, each later one adding a bounce.
//! Baked bricks are written into the GPU texture in place. The finished bake is saved, and a later launch with the
//! same map, sun and settings loads it instead of baking.
//!
//! - `geometry`: the zones' triangles, gathered as they load, and which bricks are kept
//! - `albedo`: each mesh's surface colour
//! - `trace`: the ray tracer, light arriving at a probe
//! - `bake`: bake jobs, the quick pass and brick batches
//! - `schedule`: what to bake when, and the volume's entity
//! - `volume`: the kept bricks in their texture layout (atlas, brick index), and their upload
//! - `cache`: the finished bake on disk

mod albedo;
mod bake;
mod cache;
mod geometry;
mod schedule;
mod trace;
mod volume;

use bevy::{
    prelude::*,
    render::{Render, RenderApp, RenderSystems},
};

pub fn plugin(app: &mut App) {
    let shared = volume::Shared::default();
    app.init_resource::<GiSettings>()
        .init_resource::<geometry::Geometry>()
        .init_resource::<schedule::Baker>()
        .init_resource::<GiProgress>()
        .init_resource::<GiSuppressed>()
        .insert_resource(shared.clone())
        .add_observer(geometry::gather_geometry)
        .add_systems(Update, (schedule::schedule, schedule::progress).chain());
    if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
        render_app.insert_resource(shared).add_systems(
            Render,
            volume::upload.in_set(RenderSystems::PrepareResources),
        );
    }
}

#[derive(Resource, Clone, Copy, PartialEq)]
pub struct GiSettings {
    pub enabled: bool,
    /// Multiplies the baked light.
    pub strength: f32,
    /// Multiplies the sky's light in the bake.
    pub sky: f32,
    /// Distance between probes, in metres.
    pub spacing: f32,
    /// Share of a probe's rays hitting backfaces above which it counts as inside geometry.
    pub backfaces: f32,
    /// Rays traced per probe: more is smoother, the bake time scales with it.
    pub rays: u32,
    /// Light bounces: each adds a full pass over the map.
    pub bounces: u32,
}

impl Default for GiSettings {
    fn default() -> Self {
        // `THPG_NO_GI=1` starts with it off, for benchmarking
        let enabled = std::env::var_os("THPG_NO_GI").is_none();
        Self {
            enabled,
            strength: 1.0,
            sky: 1.0,
            spacing: 5.0,
            backfaces: 0.3,
            rays: 128,
            bounces: 2,
        }
    }
}

/// Turns GI off without touching the setting: report mode sets it, so reports are taken without GI. The bake is
/// kept and resumes after; only a lighting change meanwhile rebakes it.
#[derive(Resource, Default)]
pub struct GiSuppressed(pub bool);

/// How far the full bake is, 0..1, across all its passes; `None` when not baking.
#[derive(Resource, Default, PartialEq)]
pub struct GiProgress(pub Option<f32>);
