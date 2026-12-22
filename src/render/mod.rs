//! Rendering: camera and display settings (`camera`), sun, sky and cached cascades (`sky`, `shadows`),
//! materials (`layers`, `water`) and baked global illumination (`gi`). Shaders are in `crate::shaders`.

pub mod camera;
pub mod gi;
pub mod layers;
mod shadows;
pub mod sky;
pub mod water;
