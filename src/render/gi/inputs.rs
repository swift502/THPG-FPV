//! What a bake depends on besides the map, and the part of the cache key made from it.

use bytemuck::{Pod, Zeroable};

use super::{
    GiSettings,
    atlas::{Atlas, WIDTH},
};
use crate::render::sky::SunAngles;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Inputs {
    pub sun: SunAngles,
    pub rays: u32,
    pub denoise_passes: u32,
    pub emissive_strength: f32,
}

impl Inputs {
    pub fn new(sun: SunAngles, settings: &GiSettings) -> Self {
        Self {
            sun,
            rays: settings.rays,
            denoise_passes: settings.denoise_passes,
            emissive_strength: settings.emissive_strength,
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
            width: WIDTH,
            height,
            checksum,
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
    width: u32,
    height: u32,
    checksum: u32,
}

#[cfg(feature = "dev")]
impl Key {
    /// The inputs it was made from, if the settings allow them.
    pub fn inputs(&self) -> Option<Inputs> {
        use super::{GI_RAYS, MAX_DENOISE_PASSES, MAX_EMISSIVE_STRENGTH};

        (self.azimuth.is_finite()
            && self.elevation.is_finite()
            && self.width == WIDTH
            && GI_RAYS.contains(&self.rays)
            && (1..=MAX_DENOISE_PASSES).contains(&self.denoise_passes)
            && (0.0..=MAX_EMISSIVE_STRENGTH).contains(&self.emissive_strength))
        .then_some(Inputs {
            sun: SunAngles {
                azimuth: self.azimuth,
                elevation: self.elevation,
            },
            rays: self.rays,
            denoise_passes: self.denoise_passes,
            emissive_strength: self.emissive_strength,
        })
    }
}

#[cfg(all(test, feature = "dev"))]
mod tests {
    use super::*;
    use crate::render::gi::{GI_RAYS, MAX_DENOISE_PASSES};

    #[test]
    fn keys_give_back_the_inputs_of_every_preset() {
        let mut inputs = Inputs::new(SunAngles::DEFAULT, &GiSettings::default());
        let saved = |inputs: &Inputs| inputs.key_for(7296, 123).inputs();
        for rays in GI_RAYS {
            for denoise_passes in 1..=MAX_DENOISE_PASSES {
                inputs.rays = rays;
                inputs.denoise_passes = denoise_passes;
                assert!(saved(&inputs) == Some(inputs));
            }
        }
        inputs.emissive_strength = 7500.0;
        assert!(saved(&inputs) == Some(inputs));
        inputs.rays = 0;
        assert!(saved(&inputs).is_none());
    }
}
