//! Rendering: the camera and display settings (`camera`), sun and sky (`sky`), the world's own materials
//! (`layers`, `water`) and baked global illumination (`gi`). The shaders are in `crate::shaders`.

pub mod camera;
pub mod gi;
pub mod layers;
pub mod sky;
pub mod water;
