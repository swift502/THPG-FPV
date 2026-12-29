//! Rendering: camera (`camera`), display settings and window (`display`), sun, sky and cached cascades (`sky`, `shadows`),
//! materials (`layers`, `water`, `puddles`), water jets (`particles`) and baked global illumination (`gi`).
//! `warmup` prepares map pipelines before zone changes.
//! `latency` paces input, pose sampling and presentation.
//! `samplers` shares GPU samplers. `batches` reports draw counts. Shaders are in `crate::shaders`.

mod batches;
pub mod camera;
pub mod display;
pub mod gi;
pub mod latency;
pub mod layers;
mod particles;
pub mod puddles;
mod samplers;
mod shadows;
pub mod sky;
mod warmup;
pub mod water;

use bevy::{
    diagnostic::{EntityCountDiagnosticsPlugin, LogDiagnosticsPlugin},
    prelude::*,
    render::diagnostic::RenderDiagnosticsPlugin,
};

pub fn plugin(app: &mut App) {
    app.add_plugins((
        samplers::plugin,
        layers::plugin,
        water::plugin,
        puddles::plugin,
        particles::plugin,
        shadows::plugin,
        sky::plugin,
        camera::plugin,
        display::plugin,
        gi::plugin,
        warmup::plugin,
        latency::plugin,
    ));
    if crate::env::flag("THPG_PROFILE") {
        app.add_plugins((
            batches::plugin,
            RenderDiagnosticsPlugin,
            EntityCountDiagnosticsPlugin::default(),
            LogDiagnosticsPlugin::default(),
        ));
    }
}
