//! Tagging mode: material tags (see [`crate::world::tags`]). 1, 2, 4, 5 and 6 toggle no collision, wire, no GI occlusion,
//! no sway and no shadow on the targeted material, wherever it is used; 3 steps it through high emissive, low emissive and neither. Tagged materials are drawn solid and unlit in the tag's
//! colour. Collision reloads on a change of the first two, the lightmap on 3 and 4.
//! The same colouring shows meshes with rebuilt normals in purple in rebuilt normals mode.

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
        tags::{
            Emissive, LowEmissive, NoCollision, NoGiOcclusion, NoShadow, NoSway, Tag, Tagged, Wire,
        },
    },
};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (
            (
                toggle::<NoCollision>(KeyCode::Digit1),
                toggle::<Wire>(KeyCode::Digit2),
                cycle_emissive,
                toggle::<NoGiOcclusion>(KeyCode::Digit4),
                toggle::<NoSway>(KeyCode::Digit5),
                toggle::<NoShadow>(KeyCode::Digit6),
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

/// 3 steps the targeted material: neither, high, low.
fn cycle_emissive(
    keys: Res<ButtonInput<KeyCode>>,
    mut inspect: ResMut<Inspect>,
    mut high: ResMut<Tagged<Emissive>>,
    mut low: ResMut<Tagged<LowEmissive>>,
) {
    if !keys.just_pressed(KeyCode::Digit3) {
        return;
    }
    inspect.status = match &inspect.target {
        Some(Target { material, .. }) if material != "?" => {
            let result = if high.contains(material) {
                high.toggle(material)
                    .and_then(|_| low.toggle(material))
                    .map(|_| LowEmissive::NAME)
            } else if low.contains(material) {
                low.toggle(material).map(|_| "emissive off")
            } else {
                high.toggle(material).map(|_| Emissive::NAME)
            };
            match result {
                Ok(state) => format!("material {material}: {state}"),
                Err(e) => {
                    error!("saving emissive tags: {e}");
                    format!("couldn't save emissive tags: {e}")
                }
            }
        }
        _ => "no material under the crosshair".into(),
    };
}

/// Every tag.
#[derive(SystemParam)]
pub(super) struct MaterialTags<'w> {
    no_collision: Res<'w, Tagged<NoCollision>>,
    wire: Res<'w, Tagged<Wire>>,
    emissive: Res<'w, Tagged<Emissive>>,
    low_emissive: Res<'w, Tagged<LowEmissive>>,
    no_gi_occlusion: Res<'w, Tagged<NoGiOcclusion>>,
    no_sway: Res<'w, Tagged<NoSway>>,
    no_shadow: Res<'w, Tagged<NoShadow>>,
}

impl MaterialTags<'_> {
    /// A material's tags, for the readout.
    pub fn names(&self, material: &str) -> String {
        [
            (self.no_collision.contains(material), NoCollision::NAME),
            (self.wire.contains(material), Wire::NAME),
            (self.emissive.contains(material), Emissive::NAME),
            (self.low_emissive.contains(material), LowEmissive::NAME),
            (self.no_gi_occlusion.contains(material), NoGiOcclusion::NAME),
            (self.no_sway.contains(material), NoSway::NAME),
            (self.no_shadow.contains(material), NoShadow::NAME),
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
            || self.low_emissive.is_changed()
            || self.no_gi_occlusion.is_changed()
            || self.no_sway.is_changed()
            || self.no_shadow.is_changed()
    }

    /// The colour of a material's tag, the lighting ones first.
    fn tint(&self, material: &str) -> Option<Tint> {
        if self.no_shadow.contains(material) {
            Some(Tint::NoShadow)
        } else if self.no_gi_occlusion.contains(material) {
            Some(Tint::NoGiOcclusion)
        } else if self.emissive.contains(material) {
            Some(Tint::Emissive)
        } else if self.low_emissive.contains(material) {
            Some(Tint::LowEmissive)
        } else if self.no_sway.contains(material) {
            // before no collision, which all foliage has
            Some(Tint::NoSway)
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
    LowEmissive,
    NoSway,
    NoShadow,
}

impl Tint {
    /// Red, green, blue, yellow, purple, cyan, orange and pink, in the order above.
    const COLOURS: [Color; 8] = [
        Color::srgb(1.0, 0.0, 0.0),
        Color::srgb(0.0, 1.0, 0.0),
        Color::srgb(0.0, 0.0, 1.0),
        Color::srgb(1.0, 1.0, 0.0),
        Color::linear_rgb(4.0, 0.03, 12.0),
        Color::srgb(0.0, 1.0, 1.0),
        Color::srgb(1.0, 0.45, 0.0),
        Color::srgb(1.0, 0.3, 0.7),
    ];
}

/// [`tint`] draws the mesh in a [`Tint`] instead of its [`MapSurface`].
#[derive(Component)]
struct Tinted;

/// Colours tagged materials in tagging mode, and meshes with rebuilt normals in their mode.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn tint(
    mut commands: Commands,
    inspect: Res<Inspect>,
    tags: MaterialTags,
    mut shown: Local<Option<Mode>>,
    added: Query<(), Added<ZoneMesh>>,
    mut colours: Local<Option<[Handle<StandardMaterial>; 8]>>,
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
