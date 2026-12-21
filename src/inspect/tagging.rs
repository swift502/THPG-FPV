//! Tagging mode: material tags, saved to `data/` (dev builds). 1 toggles whether the targeted material collides
//! (`no_collision.json`, see [`crate::fpv::drone::NoCollision`]), 2 whether it is a wire (`wires.json`, see
//! [`crate::fpv::drone::Wires`], which collide only with the menu's Wire collision on). No-collision materials are drawn
//! solid unlit red, wires green. Collision reloads on change.

use bevy::{ecs::system::EntityCommands, gltf::GltfMaterialName, prelude::*};

use super::{Inspect, Mode, Probe, in_mode};
use crate::{
    fpv::drone::{NoCollision, Wires},
    render::layers::{BlendLayered, BlendStandard, LayeredMaterial},
};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (
            toggle
                .after(Probe)
                .run_if(crate::ui::menu::controls_active)
                .run_if(in_mode(Mode::Tagging)),
            tint,
        )
            .chain(),
    );
}

/// 1: toggles whether the targeted material collides with the drone; 2: whether it is a wire.
fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut inspect: ResMut<Inspect>,
    mut no_collision: ResMut<NoCollision>,
    mut wires: ResMut<Wires>,
) {
    let collision = keys.just_pressed(KeyCode::Digit1);
    if !collision && !keys.just_pressed(KeyCode::Digit2) {
        return;
    }
    inspect.status = match inspect.target.as_ref().map(|t| t.material.clone()) {
        Some(material) if material != "?" => {
            if collision {
                if no_collision.toggle(&material) {
                    format!("material {material}: no collision")
                } else {
                    format!("material {material} collides again")
                }
            } else if wires.toggle(&material) {
                format!("material {material}: wire")
            } else {
                format!("material {material}: not a wire")
            }
        }
        _ => "no material under the crosshair".into(),
    };
}

/// A mesh's own material while [tint] draws it in a tag colour.
#[derive(Component)]
enum Untinted {
    Standard(Handle<StandardMaterial>),
    Layered(Handle<LayeredMaterial>),
    BlendStandard(Handle<BlendStandard>),
    BlendLayered(Handle<BlendLayered>),
}

impl Untinted {
    /// Puts the material back in place of the tag colour.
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

/// In tagging mode, no-collision materials are drawn red and wires green; otherwise they get their own back.
#[allow(clippy::type_complexity)]
fn tint(
    mut commands: Commands,
    inspect: Res<Inspect>,
    no_collision: Res<NoCollision>,
    wires: Res<Wires>,
    mut shown: Local<bool>,
    mut colours: Local<Option<[Handle<StandardMaterial>; 2]>>,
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
    let show = inspect.mode == Some(Mode::Tagging);
    if show == *shown && !no_collision.is_changed() && !wires.is_changed() {
        return;
    }
    *shown = show;
    let colours = colours
        .get_or_insert_with(|| {
            [Color::srgb(1.0, 0.0, 0.0), Color::srgb(0.0, 1.0, 0.0)].map(|base_color| {
                materials.add(StandardMaterial {
                    base_color,
                    unlit: true,
                    ..default()
                })
            })
        })
        .clone();
    for (entity, name, standard, layered, blend_standard, blend_layered, untinted) in &meshes {
        let wanted = if !show {
            None
        } else if no_collision.0.contains(&name.0) {
            Some(&colours[0])
        } else if wires.0.contains(&name.0) {
            Some(&colours[1])
        } else {
            None
        };
        let mut e = commands.entity(entity);
        match (wanted, untinted) {
            (Some(colour), None) => {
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
                e.insert((original, MeshMaterial3d(colour.clone())));
            }
            (Some(colour), Some(_)) => {
                e.insert(MeshMaterial3d(colour.clone()));
            }
            (None, Some(original)) => {
                e.remove::<Untinted>();
                original.restore(&mut e);
            }
            _ => {}
        }
    }
}
