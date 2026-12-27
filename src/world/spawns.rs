//! Where the drone can be spawned, per world segment (`data/spawns.json`, the spawn editor): the drone's pose and
//! the view spawn selection (`ui::spawn`) shows the segment from. Selection goes through them in the file's order.

use bevy::prelude::*;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::paths;

/// The drone on the ground.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Point {
    pub position: [f32; 3],
    /// Degrees around world Y.
    pub yaw: f32,
}

/// A camera pose, angles in degrees.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct View {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

impl View {
    pub fn camera(&self) -> Transform {
        let rotation = Quat::from_euler(
            EulerRot::YXZ,
            self.yaw.to_radians(),
            self.pitch.to_radians(),
            0.0,
        );
        Transform::from_translation(self.position.into()).with_rotation(rotation)
    }
}

/// A segment is offered once it has both.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn: Option<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
}

/// `spawns.json`: segment -> its spawn.
#[derive(Resource, Serialize, Deserialize)]
pub struct Spawns(pub IndexMap<String, Entry>);

impl Spawns {
    const FILE: &str = "spawns.json";

    pub fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/spawns.json"))
    }

    pub fn save(&self) -> std::io::Result<()> {
        paths::write_json(Self::FILE, self)
    }

    /// The segments that have a spawn point and a view, in the file's order.
    pub fn zones(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(|(_, e)| e.spawn.is_some() && e.view.is_some())
            .map(|(n, _)| n.as_str())
    }
}
