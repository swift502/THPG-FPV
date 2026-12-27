//! Lamps placed by hand (`data/lights.json`, the light editor). They exist only in the baked lightmap (`render::gi`).

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Yellowish, all around.
    Point,
    /// A white cone, straight down or up.
    Spot,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Light {
    pub kind: Kind,
    pub position: [f32; 3],
    /// A spot light shines up instead of down.
    #[serde(default)]
    pub up: bool,
}

impl Light {
    pub fn colour(&self) -> LinearRgba {
        match self.kind {
            Kind::Point => LinearRgba::rgb(1.0, 0.72, 0.36),
            Kind::Spot => LinearRgba::WHITE,
        }
    }

    /// A spot light's direction. `None` for a point light.
    pub fn axis(&self) -> Option<Vec3> {
        (self.kind == Kind::Spot).then_some(if self.up { Vec3::Y } else { Vec3::NEG_Y })
    }
}

/// `lights.json`.
#[derive(Resource, Serialize, Deserialize)]
pub struct Lights(pub Vec<Light>);

impl Lights {
    const FILE: &str = "lights.json";

    pub fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/lights.json"))
    }

    #[cfg(feature = "dev")]
    pub fn save(&self) -> std::io::Result<()> {
        paths::write_json(Self::FILE, self)
    }
}
