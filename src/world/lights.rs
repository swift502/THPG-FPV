//! Lamps placed by hand (`data/lights.json`, the light editor). They exist only in the baked lightmap (`render::gi`).

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Yellowish, all around.
    Point,
    /// A white cone, straight down.
    SpotDown,
    /// A white cone, straight up.
    SpotUp,
    /// White, all around, dimmer than `Point`.
    WhitePoint,
}

impl Kind {
    /// The next type in the editor's cycle.
    pub fn next(self) -> Self {
        match self {
            Kind::Point => Kind::SpotDown,
            Kind::SpotDown => Kind::SpotUp,
            Kind::SpotUp => Kind::WhitePoint,
            Kind::WhitePoint => Kind::Point,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Point => "point",
            Kind::SpotDown => "spot down",
            Kind::SpotUp => "spot up",
            Kind::WhitePoint => "white point",
        }
    }

    pub fn colour(self) -> LinearRgba {
        match self {
            Kind::Point => LinearRgba::rgb(1.0, 0.72, 0.36),
            Kind::SpotDown | Kind::SpotUp | Kind::WhitePoint => LinearRgba::WHITE,
        }
    }

    /// Scales the point or spot strength (`render::gi`).
    pub fn brightness(self) -> f32 {
        match self {
            Kind::Point | Kind::SpotDown | Kind::SpotUp => 1.0,
            Kind::WhitePoint => 0.3,
        }
    }

    /// A spot light's direction. `None` for a point light.
    pub fn axis(self) -> Option<Vec3> {
        match self {
            Kind::Point | Kind::WhitePoint => None,
            Kind::SpotDown => Some(Vec3::NEG_Y),
            Kind::SpotUp => Some(Vec3::Y),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Light {
    pub kind: Kind,
    pub position: [f32; 3],
}

/// `lights.json`.
#[derive(Resource, Serialize, Deserialize)]
pub struct Lights(pub Vec<Light>);

impl Lights {
    const FILE: &str = "lights.json";

    pub fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/lights.json"))
    }

    pub fn save(&self) -> std::io::Result<()> {
        paths::write_json(Self::FILE, self)
    }
}
