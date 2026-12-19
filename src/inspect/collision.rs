//! Collision mode: materials the drone flies through (`no_collision.json`, see [`crate::drone::NoCollision`]) are drawn
//! solid unlit red; 1 toggles whether the targeted material collides. Collision reloads on change.

use bevy::{ecs::system::EntityCommands, gltf::GltfMaterialName, prelude::*};

use super::{Inspect, Mode, Probe, in_mode};
use crate::{
    drone::NoCollision,
    layers::{BlendLayered, BlendStandard, LayeredMaterial},
};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (
            toggle
                .after(Probe)
                .run_if(crate::menu::controls_active)
                .run_if(in_mode(Mode::Collision)),
            tint,
        )
            .chain(),
    );
}

/// 1: toggles whether the targeted material collides with the drone.
fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut inspect: ResMut<Inspect>,
    mut no_collision: ResMut<NoCollision>,
) {
    if !keys.just_pressed(KeyCode::Digit1) {
        return;
    }
    inspect.status = match inspect.target.as_ref().map(|t| t.material.clone()) {
        Some(material) if material != "?" => {
            if no_collision.toggle(&material) {
                format!("material {material} collides again")
            } else {
                format!("material {material}: no collision")
            }
        }
        _ => "no material under the crosshair".into(),
    };
}

/// A mesh's own material while [tint] draws it red.
#[derive(Component)]
enum Untinted {
    Standard(Handle<StandardMaterial>),
    Layered(Handle<LayeredMaterial>),
    BlendStandard(Handle<BlendStandard>),
    BlendLayered(Handle<BlendLayered>),
}

impl Untinted {
    /// Puts the material back in place of the red one.
    fn restore(&self, e: &mut EntityCommands) {
        fn swap<M: Material>(e: &mut EntityCommands, material: &Handle<M>) {
            e.remove::<MeshMaterial3d<StandardMaterial>>()
                .insert(MeshMaterial3d(material.clone()));
        }
        match self {
            Self::Standard(h) => {
                e.insert(MeshMaterial3d(h.clone()));
            }
            Self::Layered(h) => swap(e, h),
            Self::BlendStandard(h) => swap(e, h),
            Self::BlendLayered(h) => swap(e, h),
        }
    }
}

/// In collision mode, no-collision materials are drawn red; otherwise they get their own back.
#[allow(clippy::type_complexity)]
fn tint(
    mut commands: Commands,
    inspect: Res<Inspect>,
    no_collision: Res<NoCollision>,
    mut shown: Local<bool>,
    mut red: Local<Option<Handle<StandardMaterial>>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    meshes: Query<(
        Entity,
        &GltfMaterialName,
        Option<&MeshMaterial3d<StandardMaterial>>,
        Option<&MeshMaterial3d<LayeredMaterial>>,
        Option<&MeshMaterial3d<BlendStandard>>,
        Option<&MeshMaterial3d<BlendLayered>>,
        Option<&Untinted>,
    )>,
) {
    let show = inspect.mode == Some(Mode::Collision);
    if show == *shown && !no_collision.is_changed() {
        return;
    }
    *shown = show;
    let red = red
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.0, 0.0),
                unlit: true,
                ..default()
            })
        })
        .clone();
    for (entity, name, standard, layered, blend_standard, blend_layered, untinted) in &meshes {
        let wanted = show && no_collision.0.contains(&name.0);
        let mut e = commands.entity(entity);
        match (wanted, untinted) {
            (true, None) => {
                let original = if let Some(m) = blend_standard {
                    e.remove::<MeshMaterial3d<BlendStandard>>();
                    Untinted::BlendStandard(m.0.clone())
                } else if let Some(m) = blend_layered {
                    e.remove::<MeshMaterial3d<BlendLayered>>();
                    Untinted::BlendLayered(m.0.clone())
                } else if let Some(m) = layered {
                    e.remove::<MeshMaterial3d<LayeredMaterial>>();
                    Untinted::Layered(m.0.clone())
                } else if let Some(m) = standard {
                    Untinted::Standard(m.0.clone())
                } else {
                    continue;
                };
                e.insert((original, MeshMaterial3d(red.clone())));
            }
            (false, Some(original)) => {
                e.remove::<Untinted>();
                original.restore(&mut e);
            }
            _ => {}
        }
    }
}
