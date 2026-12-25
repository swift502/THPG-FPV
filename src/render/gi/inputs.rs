//! What a bake depends on besides the map, and the part of the cache key made from it.

use std::sync::Arc;

use bevy::math::Vec3;
use bytemuck::{Pod, Zeroable};

use super::{
    GiSettings,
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
            denoise_passes: settings.denoise_passes,
            emissive_strength: settings.emissive_strength,
            low_emissive_strength: settings.low_emissive_strength,
            spot_angle: settings.spot_angle,
            point_light_strength: settings.point_light_strength,
            spot_light_strength: settings.spot_light_strength,
            point_light_radius: settings.point_light_radius,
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
    /// The inputs it was made from, if the settings allow them. The key only has a hash of the lights: none here.
    pub fn inputs(&self) -> Option<Inputs> {
        use super::{
            GI_RAYS, MAX_DENOISE_PASSES, MAX_EMISSIVE_STRENGTH, MAX_LIGHT_RADIUS,
            MAX_LIGHT_STRENGTH, SPOT_ANGLES,
        };

        (self.azimuth.is_finite()
            && self.elevation.is_finite()
            && self.width == WIDTH
            && GI_RAYS.contains(&self.rays)
            && (1..=MAX_DENOISE_PASSES).contains(&self.denoise_passes)
            && (0.0..=MAX_EMISSIVE_STRENGTH).contains(&self.emissive_strength)
            && (0.0..=MAX_EMISSIVE_STRENGTH).contains(&self.low_emissive_strength)
            && SPOT_ANGLES.contains(&self.spot_angle)
            && (0.0..=MAX_LIGHT_STRENGTH).contains(&self.point_light_strength)
            && (0.0..=MAX_LIGHT_STRENGTH).contains(&self.spot_light_strength)
            && (0.0..=MAX_LIGHT_RADIUS).contains(&self.point_light_radius))
        .then_some(Inputs {
            sun: SunAngles {
                azimuth: self.azimuth,
                elevation: self.elevation,
            },
            rays: self.rays,
            denoise_passes: self.denoise_passes,
            emissive_strength: self.emissive_strength,
            low_emissive_strength: self.low_emissive_strength,
            spot_angle: self.spot_angle,
            point_light_strength: self.point_light_strength,
            spot_light_strength: self.spot_light_strength,
            point_light_radius: self.point_light_radius,
            lights: Default::default(),
        })
    }
}

#[cfg(all(test, feature = "dev"))]
mod tests {
    use super::*;
    use crate::render::gi::{GI_RAYS, MAX_DENOISE_PASSES};

    #[test]
    fn keys_give_back_the_inputs_of_every_preset() {
        let mut inputs = Inputs::new(
            SunAngles::DEFAULT,
            &GiSettings::default(),
            Default::default(),
        );
        let saved = |inputs: &Inputs| inputs.key_for(7296, 123).inputs();
        for rays in GI_RAYS {
            for denoise_passes in 1..=MAX_DENOISE_PASSES {
                inputs.rays = rays;
                inputs.denoise_passes = denoise_passes;
                assert!(saved(&inputs) == Some(inputs.clone()));
            }
        }
        inputs.emissive_strength = 7500.0;
        assert!(saved(&inputs) == Some(inputs.clone()));
        inputs.rays = 0;
        assert!(saved(&inputs).is_none());
    }
}
