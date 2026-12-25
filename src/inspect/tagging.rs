//! Tagging mode: material tags, saved to `data/` (dev builds). 1 toggles whether the targeted material collides
//! (`no_collision.json`, see [`crate::fpv::drone::NoCollision`]), 2 whether it is a wire (`wires.json`, see
//! [`crate::fpv::drone::Wires`], which collide only with the menu's Wire collision on). No-collision materials are drawn
//! solid unlit red, wires green. Collision reloads on change.
//! 3 toggles emission (blue, `emissive.json`), 4 toggles GI pass-through
//! (yellow, `no_gi_occlusion.json`). Both invalidate the lightmap.
//! The same material swap highlights primitives with rebuilt normals in purple in V mode.

use bevy::{
    ecs::system::EntityCommands,
    gltf::{GltfExtras, GltfMaterialName},
    prelude::*,
};

use super::{Inspect, Mode, Probe, in_mode};
use crate::{
    fpv::drone::{NoCollision, Wires},
    render::gi::{EmissiveMaterials, NoGiOcclusion},
    render::layers::{self, BlendLayered, BlendStandard, LayeredMaterial},
    world::{ShadowProxy, ZoneMesh},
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

/// Toggle a tag on every use of the material under the crosshair.
fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut inspect: ResMut<Inspect>,
    mut no_collision: ResMut<NoCollision>,
    mut wires: ResMut<Wires>,
    mut emissive: ResMut<EmissiveMaterials>,
    mut no_occlusion: ResMut<NoGiOcclusion>,
) {
    let collision = keys.just_pressed(KeyCode::Digit1);
    let wire = keys.just_pressed(KeyCode::Digit2);
    let light = keys.just_pressed(KeyCode::Digit3);
    if !collision && !wire && !light && !keys.just_pressed(KeyCode::Digit4) {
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
            } else if wire {
                let tag = if wires.toggle(&material) {
                    "wire"
                } else {
                    "not a wire"
                };
                format!("material {material}: {tag}")
            } else if light {
                match emissive.toggle(&material) {
                    Ok(true) => format!("material {material}: emissive"),
                    Ok(false) => format!("material {material}: emission off"),
                    Err(e) => format!("couldn't save emissive tag: {e}"),
                }
            } else {
                match no_occlusion.toggle(&material) {
                    Ok(true) => format!("material {material}: no GI occlusion"),
                    Ok(false) => format!("material {material}: GI occlusion restored"),
                    Err(e) => format!("couldn't save GI occlusion tag: {e}"),
                }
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

/// Red, green, blue and yellow mark material tags. Purple marks a rebuilt primitive, even if other meshes share its material.
#[allow(clippy::type_complexity)]
fn tint(
    mut commands: Commands,
    inspect: Res<Inspect>,
    no_collision: Res<NoCollision>,
    wires: Res<Wires>,
    emissive: Res<EmissiveMaterials>,
    no_occlusion: Res<NoGiOcclusion>,
    mut shown: Local<Option<Mode>>,
    added: Query<(), Added<ZoneMesh>>,
    mut colours: Local<Option<[Handle<StandardMaterial>; 5]>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    meshes: Query<
        (
            Entity,
            Option<&GltfMaterialName>,
            Option<&GltfExtras>,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&MeshMaterial3d<LayeredMaterial>>,
            Option<&MeshMaterial3d<BlendStandard>>,
            Option<&MeshMaterial3d<BlendLayered>>,
            Option<&Untinted>,
        ),
        (With<ZoneMesh>, Without<ShadowProxy>),
    >,
) {
    let mode = inspect
        .mode
        .filter(|m| matches!(m, Mode::Tagging | Mode::Normals));
    let tags_changed = mode == Some(Mode::Tagging)
        && (no_collision.is_changed()
            || wires.is_changed()
            || emissive.is_changed()
            || no_occlusion.is_changed());
    if mode == *shown && !tags_changed && (mode.is_none() || added.is_empty()) {
        return;
    }
    *shown = mode;
    let colours = colours
        .get_or_insert_with(|| {
            [
                Color::srgb(1.0, 0.0, 0.0),
                Color::srgb(0.0, 1.0, 0.0),
                Color::linear_rgb(4.0, 0.03, 12.0),
                Color::srgb(0.0, 0.0, 1.0),
                Color::srgb(1.0, 1.0, 0.0),
            ]
            .map(|base_color| {
                materials.add(StandardMaterial {
                    base_color,
                    unlit: true,
                    ..default()
                })
            })
        })
        .clone();
    for (entity, name, extras, standard, layered, blend_standard, blend_layered, untinted) in
        &meshes
    {
        let extras = extras.map(|e| e.value.as_str());
        let wanted = match mode {
            Some(Mode::Normals) if layers::flag(extras, "rebuilt_normals") => Some(&colours[2]),
            Some(Mode::Tagging) if name.is_some_and(|n| no_occlusion.0.contains(&n.0)) => {
                Some(&colours[4])
            }
            Some(Mode::Tagging) if name.is_some_and(|n| emissive.0.contains(&n.0)) => {
                Some(&colours[3])
            }
            Some(Mode::Tagging) if name.is_some_and(|n| no_collision.0.contains(&n.0)) => {
                Some(&colours[0])
            }
            Some(Mode::Tagging) if name.is_some_and(|n| wires.0.contains(&n.0)) => {
                Some(&colours[1])
            }
            _ => None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gi_tags_follow_the_material_and_restore_the_original() {
        let mut app = App::new();
        app.insert_resource(Inspect {
            mode: Some(Mode::Tagging),
            ..default()
        })
        .init_resource::<NoCollision>()
        .init_resource::<Wires>()
        .init_resource::<EmissiveMaterials>()
        .init_resource::<NoGiOcclusion>()
        .init_resource::<Assets<StandardMaterial>>()
        .add_systems(Update, tint);
        let original = Handle::<LayeredMaterial>::default();
        let mut spawn = |name: &str| {
            app.world_mut()
                .spawn((
                    ZoneMesh { lod: false },
                    GltfMaterialName(name.into()),
                    MeshMaterial3d(original.clone()),
                ))
                .id()
        };
        let id = spawn("lamp");
        let other = spawn("lamp");
        let unrelated = spawn("grate");
        app.world_mut()
            .resource_mut::<EmissiveMaterials>()
            .0
            .insert("lamp".into());
        app.update();
        let check = |app: &App, expected| {
            for entity in [id, other] {
                let handle = app
                    .world()
                    .get::<MeshMaterial3d<StandardMaterial>>(entity)
                    .unwrap();
                let mat = app
                    .world()
                    .resource::<Assets<StandardMaterial>>()
                    .get(&handle.0)
                    .unwrap();
                assert_eq!(mat.base_color, expected);
                assert!(mat.unlit);
            }
            assert!(app.world().get::<Untinted>(unrelated).is_none());
        };
        check(&app, Color::srgb(0., 0., 1.));
        app.world_mut()
            .resource_mut::<NoGiOcclusion>()
            .0
            .insert("lamp".into());
        app.update();
        check(&app, Color::srgb(1., 1., 0.));
        app.world_mut().resource_mut::<NoGiOcclusion>().0.clear();
        app.update();
        check(&app, Color::srgb(0., 0., 1.));
        app.world_mut()
            .resource_mut::<EmissiveMaterials>()
            .0
            .clear();
        app.update();
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<LayeredMaterial>>(id)
                .unwrap()
                .0,
            original
        );
        assert!(app.world().get::<Untinted>(id).is_none());
    }

    #[test]
    fn v_tints_only_rebuilt_primitives_and_restores_the_original() {
        let mut app = App::new();
        app.insert_resource(Inspect {
            mode: None,
            ..default()
        })
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<NoCollision>()
        .init_resource::<Wires>()
        .init_resource::<EmissiveMaterials>()
        .init_resource::<NoGiOcclusion>()
        .init_resource::<Assets<StandardMaterial>>()
        .add_systems(Update, (super::super::toggle, tint).chain());
        let original = Handle::<LayeredMaterial>::default();
        let mut spawn = || {
            app.world_mut()
                .spawn((ZoneMesh { lod: false }, MeshMaterial3d(original.clone())))
                .id()
        };
        let other = spawn();
        let rebuilt = spawn();
        app.world_mut().entity_mut(rebuilt).insert(GltfExtras {
            value: r#"{"rebuilt_normals":true}"#.into(),
        });

        let press_v = |app: &mut App| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(KeyCode::KeyV);
            app.update();
        };
        press_v(&mut app);
        assert!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(rebuilt)
                .is_some()
        );
        assert!(app.world().get::<Untinted>(other).is_none());
        press_v(&mut app);
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<LayeredMaterial>>(rebuilt)
                .unwrap()
                .0,
            original
        );
        assert!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(rebuilt)
                .is_none()
        );
    }
}
