//! Tagging mode: material tags (see [`crate::world::tags`]). 1 to 4 toggle no collision, wire, emissive and no GI
//! occlusion on the targeted material, wherever it is used. Tagged materials are drawn solid and unlit in the tag's
//! colour. Collision reloads on a change of the first two, the lightmap on the others.
//! The same colouring shows meshes with rebuilt normals in purple in V mode.

use bevy::{
    ecs::system::SystemParam,
    gltf::{GltfExtras, GltfMaterialName},
    prelude::*,
};

use super::{Inspect, Mode, Probe, Target, in_mode};
use crate::{
    render::layers,
    world::{
        MapSurface, ShadowProxy, ZoneMesh,
        tags::{Emissive, NoCollision, NoGiOcclusion, Tag, Tagged, Wire},
    },
};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (
            (
                toggle::<NoCollision>(KeyCode::Digit1),
                toggle::<Wire>(KeyCode::Digit2),
                toggle::<Emissive>(KeyCode::Digit3),
                toggle::<NoGiOcclusion>(KeyCode::Digit4),
            )
                .after(Probe)
                .run_if(crate::ui::menu::controls_active)
                .run_if(in_mode(Mode::Tagging)),
            tint,
        )
            .chain(),
    );
}

/// `key` toggles tag `T` on the targeted material.
fn toggle<T: Tag>(
    key: KeyCode,
) -> impl FnMut(Res<ButtonInput<KeyCode>>, ResMut<Inspect>, ResMut<Tagged<T>>) {
    move |keys, mut inspect, mut tagged| {
        if !keys.just_pressed(key) {
            return;
        }
        inspect.status = match &inspect.target {
            Some(Target { material, .. }) if material != "?" => match tagged.toggle(material) {
                Ok(true) => format!("material {material}: {} on", T::NAME),
                Ok(false) => format!("material {material}: {} off", T::NAME),
                Err(e) => {
                    error!("saving {}: {e}", T::FILE);
                    format!("couldn't save {}: {e}", T::FILE)
                }
            },
            _ => "no material under the crosshair".into(),
        };
    }
}

/// Every tag.
#[derive(SystemParam)]
pub(super) struct MaterialTags<'w> {
    no_collision: Res<'w, Tagged<NoCollision>>,
    wire: Res<'w, Tagged<Wire>>,
    emissive: Res<'w, Tagged<Emissive>>,
    no_gi_occlusion: Res<'w, Tagged<NoGiOcclusion>>,
}

impl MaterialTags<'_> {
    /// A material's tags, for the readout.
    pub fn names(&self, material: &str) -> String {
        [
            (self.no_collision.contains(material), NoCollision::NAME),
            (self.wire.contains(material), Wire::NAME),
            (self.emissive.contains(material), Emissive::NAME),
            (self.no_gi_occlusion.contains(material), NoGiOcclusion::NAME),
        ]
        .into_iter()
        .filter(|(tagged, _)| *tagged)
        .map(|(_, name)| format!(" ({name})"))
        .collect()
    }

    fn changed(&self) -> bool {
        self.no_collision.is_changed()
            || self.wire.is_changed()
            || self.emissive.is_changed()
            || self.no_gi_occlusion.is_changed()
    }

    /// The colour of a material's tag, the GI ones first.
    fn tint(&self, material: &str) -> Option<Tint> {
        if self.no_gi_occlusion.contains(material) {
            Some(Tint::NoGiOcclusion)
        } else if self.emissive.contains(material) {
            Some(Tint::Emissive)
        } else if self.no_collision.contains(material) {
            Some(Tint::NoCollision)
        } else if self.wire.contains(material) {
            Some(Tint::Wire)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
enum Tint {
    NoCollision,
    Wire,
    Emissive,
    NoGiOcclusion,
    RebuiltNormals,
}

impl Tint {
    /// Red, green, blue, yellow and purple, in the order above.
    const COLOURS: [Color; 5] = [
        Color::srgb(1.0, 0.0, 0.0),
        Color::srgb(0.0, 1.0, 0.0),
        Color::srgb(0.0, 0.0, 1.0),
        Color::srgb(1.0, 1.0, 0.0),
        Color::linear_rgb(4.0, 0.03, 12.0),
    ];
}

/// [`tint`] draws the mesh in a [`Tint`] instead of its [`MapSurface`].
#[derive(Component)]
struct Tinted;

/// Colours tagged materials in tagging mode, and meshes with rebuilt normals in V mode.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn tint(
    mut commands: Commands,
    inspect: Res<Inspect>,
    tags: MaterialTags,
    mut shown: Local<Option<Mode>>,
    added: Query<(), Added<ZoneMesh>>,
    mut colours: Local<Option<[Handle<StandardMaterial>; 5]>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    meshes: Query<
        (
            Entity,
            &MapSurface,
            Option<&GltfMaterialName>,
            Option<&GltfExtras>,
            Has<Tinted>,
        ),
        (With<ZoneMesh>, Without<ShadowProxy>),
    >,
) {
    let mode = inspect
        .mode
        .filter(|m| matches!(m, Mode::Tagging | Mode::Normals));
    let tags_changed = mode == Some(Mode::Tagging) && tags.changed();
    if mode == *shown && !tags_changed && (mode.is_none() || added.is_empty()) {
        return;
    }
    *shown = mode;
    let colours = colours.get_or_insert_with(|| {
        Tint::COLOURS.map(|base_color| {
            materials.add(StandardMaterial {
                base_color,
                unlit: true,
                ..default()
            })
        })
    });
    for (entity, surface, name, extras, tinted) in &meshes {
        let tint = match mode {
            Some(Mode::Normals)
                if layers::flag(extras.map(|e| e.value.as_str()), "rebuilt_normals") =>
            {
                Some(Tint::RebuiltNormals)
            }
            Some(Mode::Tagging) => name.and_then(|n| tags.tint(&n.0)),
            _ => None,
        };
        let mut mesh = commands.entity(entity);
        if let Some(tint) = tint {
            surface.cover(&mut mesh, colours[tint as usize].clone());
            mesh.insert(Tinted);
        } else if tinted {
            surface.show(&mut mesh);
            mesh.remove::<Tinted>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::layers::LayeredMaterial;

    #[test]
    fn gi_tags_follow_the_material_and_restore_the_original() {
        let mut app = App::new();
        app.insert_resource(Inspect {
            mode: Some(Mode::Tagging),
            ..default()
        })
        .insert_resource(Tagged::<NoCollision>::from([]))
        .insert_resource(Tagged::<Wire>::from([]))
        .insert_resource(Tagged::<Emissive>::from([]))
        .insert_resource(Tagged::<NoGiOcclusion>::from([]))
        .init_resource::<Assets<StandardMaterial>>()
        .add_systems(Update, tint);
        let original = Handle::<LayeredMaterial>::default();
        let mut spawn = |name: &str| {
            app.world_mut()
                .spawn((
                    ZoneMesh { lod: false },
                    GltfMaterialName(name.into()),
                    MapSurface::Layered(original.clone()),
                    MeshMaterial3d(original.clone()),
                ))
                .id()
        };
        let id = spawn("lamp");
        let other = spawn("lamp");
        let unrelated = spawn("grate");
        app.insert_resource(Tagged::<Emissive>::from(["lamp"]));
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
            assert!(app.world().get::<Tinted>(unrelated).is_none());
        };
        check(&app, Color::srgb(0., 0., 1.));
        app.insert_resource(Tagged::<NoGiOcclusion>::from(["lamp"]));
        app.update();
        check(&app, Color::srgb(1., 1., 0.));
        app.insert_resource(Tagged::<NoGiOcclusion>::from([]));
        app.update();
        check(&app, Color::srgb(0., 0., 1.));
        app.insert_resource(Tagged::<Emissive>::from([]));
        app.update();
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<LayeredMaterial>>(id)
                .unwrap()
                .0,
            original
        );
        assert!(app.world().get::<Tinted>(id).is_none());
    }

    #[test]
    fn v_tints_only_rebuilt_primitives_and_restores_the_original() {
        let mut app = App::new();
        app.insert_resource(Inspect {
            mode: None,
            ..default()
        })
        .init_resource::<ButtonInput<KeyCode>>()
        .insert_resource(Tagged::<NoCollision>::from([]))
        .insert_resource(Tagged::<Wire>::from([]))
        .insert_resource(Tagged::<Emissive>::from([]))
        .insert_resource(Tagged::<NoGiOcclusion>::from([]))
        .init_resource::<Assets<StandardMaterial>>()
        .add_systems(Update, (super::super::toggle, tint).chain());
        let original = Handle::<LayeredMaterial>::default();
        let mut spawn = || {
            app.world_mut()
                .spawn((
                    ZoneMesh { lod: false },
                    MapSurface::Layered(original.clone()),
                    MeshMaterial3d(original.clone()),
                ))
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
        assert!(app.world().get::<Tinted>(other).is_none());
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
