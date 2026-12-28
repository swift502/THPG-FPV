//! What stands still in the breeze: foliage, flags and banners move by default. The shader (`render/sway.wesl`,
//! `bevy_pbr` patch) moves every mesh with the sway attribute unless its [`MeshTag`] is 1: here, the materials tagged
//! no sway (`data/tags/no_sway.json`).

use bevy::{mesh::MeshTag, prelude::*};

use super::tags::{NoSway, Tagged};

pub fn plugin(app: &mut App) {
    app.add_systems(Update, apply);
}

/// A mesh with the sway attribute, with its glTF material's name.
#[derive(Component)]
pub struct Swaying(pub String);

fn apply(
    mut commands: Commands,
    still: Res<Tagged<NoSway>>,
    added: Query<(), Added<Swaying>>,
    swaying: Query<(Entity, &Swaying)>,
) {
    if !still.is_changed() && added.is_empty() {
        return;
    }
    for (entity, Swaying(material)) in &swaying {
        commands
            .entity(entity)
            .insert(MeshTag::new(u32::from(still.contains(material))));
    }
}
