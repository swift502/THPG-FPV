//! Which foliage stands still in the breeze. The shader (`render/sway.wesl`, `bevy_pbr` patch) moves every mesh with
//! the sway attribute unless its [`MeshTag`] is 1: here, the materials tagged no sway (`data/no_sway.json`).

use bevy::{mesh::MeshTag, prelude::*};

use super::tags::{NoSway, Tagged};

pub fn plugin(app: &mut App) {
    app.add_systems(Update, apply);
}

/// A foliage mesh, with its glTF material's name.
#[derive(Component)]
pub struct Foliage(pub String);

fn apply(
    mut commands: Commands,
    still: Res<Tagged<NoSway>>,
    added: Query<(), Added<Foliage>>,
    foliage: Query<(Entity, &Foliage)>,
) {
    if !still.is_changed() && added.is_empty() {
        return;
    }
    for (entity, Foliage(material)) in &foliage {
        commands
            .entity(entity)
            .insert(MeshTag::new(u32::from(still.contains(material))));
    }
}
