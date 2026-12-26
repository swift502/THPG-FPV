//! What a bake depends on besides the map, and the part of the cache key made from it.

use std::sync::Arc;

use bevy::math::Vec3;
use bytemuck::{Pod, Zeroable};

#[cfg(feature = "dev")]
use super::GI_RAYS;
use super::{
    DENOISE_PASSES, EMISSIVE_STRENGTH, GiSettings, LIGHT_RADIUS, LOW_EMISSIVE_STRENGTH,
    POINT_LIGHT_STRENGTH, SPOT_ANGLE, SPOT_LIGHT_STRENGTH,
    atlas::{Atlas, WIDTH},
};
use crate::{render::sky::SunAngles, world::lights::Light};

/// `Light` in `lightmap.wgsl`: position, the cone's vertical direction (0: all around), colour.
pub(super) type GpuLight = [f32; 8];

pub(super) fn gpu_lights(lights: &[Light]) -> Arc<[GpuLight]> {
    lights
        .iter()
        .map(|light| {
            let [x, y, z] = light.position;
            let c = light.colour();
            let axis = light.axis().unwrap_or(Vec3::ZERO).y;
            [x, y, z, axis, c.red, c.green, c.blue, 0.0]
        })
        .collect()
}

#[derive(Clone, PartialEq)]
pub(super) struct Inputs {
    pub sun: SunAngles,
    pub rays: u32,
    pub denoise_passes: u32,
    pub emissive_strength: f32,
    pub low_emissive_strength: f32,
    /// The spot lights' cone, degrees across.
    pub spot_angle: f32,
    pub point_light_strength: f32,
    pub spot_light_strength: f32,
    pub point_light_radius: f32,
    pub lights: Arc<[GpuLight]>,
}

impl Inputs {
    pub fn new(sun: SunAngles, settings: &GiSettings, lights: Arc<[GpuLight]>) -> Self {
        Self {
            sun,
            rays: settings.rays,
            denoise_passes: DENOISE_PASSES,
            emissive_strength: EMISSIVE_STRENGTH,
            low_emissive_strength: LOW_EMISSIVE_STRENGTH,
            spot_angle: SPOT_ANGLE,
            point_light_strength: POINT_LIGHT_STRENGTH,
            spot_light_strength: SPOT_LIGHT_STRENGTH,
            point_light_radius: LIGHT_RADIUS,
            lights,
        }
    }

    pub fn key(&self, atlas: &Atlas) -> Key {
        self.key_for(atlas.height, atlas.checksum)
    }

    fn key_for(&self, height: u32, checksum: u32) -> Key {
        Key {
            azimuth: self.sun.azimuth,
            elevation: self.sun.elevation,
            rays: self.rays,
            denoise_passes: self.denoise_passes,
            emissive_strength: self.emissive_strength,
            low_emissive_strength: self.low_emissive_strength,
            spot_angle: self.spot_angle,
            point_light_strength: self.point_light_strength,
            spot_light_strength: self.spot_light_strength,
            point_light_radius: self.point_light_radius,
            width: WIDTH,
            height,
            checksum,
            lights: crc32fast::hash(bytemuck::cast_slice(&self.lights)),
        }
    }
}

/// The inputs and the atlas's layout, as the cache file stores them. A change to it invalidates every saved bake.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Key {
    azimuth: f32,
    elevation: f32,
    rays: u32,
    denoise_passes: u32,
    emissive_strength: f32,
    low_emissive_strength: f32,
    spot_angle: f32,
    point_light_strength: f32,
    spot_light_strength: f32,
    point_light_radius: f32,
    width: u32,
    height: u32,
    checksum: u32,
    lights: u32,
}

#[cfg(feature = "dev")]
impl Key {
    /// The inputs it was made from, as far as they can be chosen: a bake made with other constants won't match them.
    /// The key only has a hash of the lights: none here.
    pub fn inputs(&self) -> Option<Inputs> {
        let known = self.azimuth.is_finite()
            && self.elevation.is_finite()
            && self.width == WIDTH
            && GI_RAYS.contains(&self.rays);
        let sun = SunAngles {
            azimuth: self.azimuth,
            elevation: self.elevation,
        };
        let settings = GiSettings {
            enabled: true,
            rays: self.rays,
        };
        known.then(|| Inputs::new(sun, &settings, Default::default()))
    }
}

#[cfg(all(test, feature = "dev"))]
mod tests {
    use super::*;

    #[test]
    fn keys_give_back_the_inputs_of_every_preset() {
        let mut inputs = Inputs::new(
            SunAngles::DEFAULT,
            &GiSettings::default(),
            Default::default(),
        );
        let saved = |inputs: &Inputs| inputs.key_for(7296, 123).inputs();
        for rays in GI_RAYS {
            inputs.rays = rays;
            assert!(saved(&inputs) == Some(inputs.clone()));
        }
        inputs.rays = 0;
        assert!(saved(&inputs).is_none());
    }
}
