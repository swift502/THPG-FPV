//! Which map meshes cast live sun shadows: all the ones that did, except materials tagged no shadow
//! (`data/tags/no_shadow.json`).

use bevy::{light::NotShadowCaster, prelude::*};

use super::tags::{NoShadow, Tagged};

pub fn plugin(app: &mut App) {
    app.add_systems(Update, apply);
}

/// On the entity that casts a mesh's shadow (the mesh, or its shadow proxy), with its glTF material's name.
#[derive(Component)]
pub struct Caster(pub String);

fn apply(
    mut commands: Commands,
    tagged: Res<Tagged<NoShadow>>,
    added: Query<(), Added<Caster>>,
    casters: Query<(Entity, &Caster, Has<NotShadowCaster>)>,
) {
    if !tagged.is_changed() && added.is_empty() {
        return;
    }
    for (entity, Caster(material), off) in &casters {
        let tagged = tagged.contains(material);
        if tagged && !off {
            commands.entity(entity).insert(NotShadowCaster);
        } else if !tagged && off {
            commands.entity(entity).remove::<NotShadowCaster>();
        }
    }
}
