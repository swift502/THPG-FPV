//! Puddles: shallow level water (`data/world/puddles.json`, edited by hand and read at start). They have the slow waves
//! of the other still water ([`super::water`]), but are clear, and in the lightmap, which that isn't.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::data_file;

pub fn plugin(app: &mut App) {
    app.init_resource::<Puddles>();
}

/// Marks a puddle's mesh: the lightmap takes it in.
#[derive(Component)]
pub struct Puddle;

/// `puddles.json`: the material names of each zone's puddles, as reports show them.
#[derive(Resource)]
pub struct Puddles(HashMap<String, Vec<String>>);

impl Default for Puddles {
    fn default() -> Self {
        Self(data_file!("world/puddles.json").load())
    }
}

impl Puddles {
    /// Whether this material is a puddle. `zone` is the zone's folder.
    pub fn contains(&self, zone: &str, material: &str) -> bool {
        self.0
            .get(zone)
            .is_some_and(|names| names.iter().any(|n| n == material))
    }
}
