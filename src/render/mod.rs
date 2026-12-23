//! Rendering: camera and display settings (`camera`), sun, sky and cached cascades (`sky`, `shadows`),
//! materials (`layers`, `water`) and baked global illumination (`gi`).
//! `warmup` prepares map pipelines before zone changes.
//! `latency` paces input, pose sampling and presentation.
//! `samplers` shares GPU samplers. `batches` reports draw counts. Shaders are in `crate::shaders`.

pub mod batches;
pub mod camera;
pub mod gi;
pub mod latency;
pub mod layers;
mod samplers;
mod shadows;
pub mod sky;
pub mod warmup;
pub mod water;
