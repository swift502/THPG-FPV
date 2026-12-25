//! Materials tagged [`Emissive`] glow in their own colour. The same strength lights the visible surface and drives the
//! lightmap, also for the additive glow panels.

use std::collections::{HashMap, HashSet};

use bevy::{gltf::GltfMaterialName, prelude::*};

use super::GiSettings;
use crate::world::{
    MapMaterials, MapSurface, Unlit,
    tags::{Emissive, Tagged},
};

/// A tagged material's own emission, put back when the tag goes.
pub(super) struct Original {
    colour: LinearRgba,
    texture: Option<Handle<Image>>,
    exposure: f32,
}

pub(super) fn apply(
    tags: Res<Tagged<Emissive>>,
    settings: Res<GiSettings>,
    unlit: Res<Unlit>,
    surfaces: Query<(&GltfMaterialName, &MapSurface)>,
    added: Query<(), Added<MapSurface>>,
    mut originals: Local<HashMap<MapSurface, Original>>,
    mut materials: MapMaterials,
) {
    if !tags.is_changed() && !settings.is_changed() && !unlit.is_changed() && added.is_empty() {
        return;
    }
    let mut seen = HashSet::new();
    for (name, surface) in &surfaces {
        let tagged = tags.contains(&name.0);
        if (!tagged && !originals.contains_key(surface)) || !seen.insert(surface) {
            continue;
        }
        materials.edit(surface, |mat| {
            if name.0.starts_with("glow_") {
                mat.unlit = unlit.0 || !tagged;
            }
            if tagged {
                originals
                    .entry(surface.clone())
                    .or_insert_with(|| Original {
                        colour: mat.emissive,
                        texture: mat.emissive_texture.clone(),
                        exposure: mat.emissive_exposure_weight,
                    });
                let tint = mat.base_color.to_linear();
                let strength = settings.emissive_strength;
                mat.emissive = LinearRgba::rgb(
                    tint.red * strength,
                    tint.green * strength,
                    tint.blue * strength,
                );
                mat.emissive_texture = mat.base_color_texture.clone();
                mat.emissive_exposure_weight = 1.0;
            } else if let Some(own) = originals.remove(surface) {
                mat.emissive = own.colour;
                mat.emissive_texture = own.texture;
                mat.emissive_exposure_weight = own.exposure;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{
        layers::{BlendLayered, BlendStandard, LayeredMaterial},
        water::{FlowMaterial, WaterMaterial},
    };

    #[test]
    fn visible_emission_tracks_strength_and_restores_material() {
        let mut app = App::new();
        app.insert_resource(Tagged::<Emissive>::from([]))
            .init_resource::<GiSettings>()
            .insert_resource(Unlit(false))
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<LayeredMaterial>>()
            .init_resource::<Assets<BlendStandard>>()
            .init_resource::<Assets<BlendLayered>>()
            .init_resource::<Assets<WaterMaterial>>()
            .init_resource::<Assets<FlowMaterial>>()
            .add_systems(Update, apply);
        let source = StandardMaterial {
            base_color: Color::linear_rgb(1., 0.5, 0.25),
            emissive: LinearRgba::rgb(0., 1., 0.),
            ..default()
        };
        let handle = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(source);
        app.world_mut().spawn((
            GltfMaterialName("lamp".into()),
            MapSurface::Standard(handle.clone()),
        ));
        let colour = |app: &App| {
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(&handle)
                .unwrap()
                .emissive
        };
        app.insert_resource(Tagged::<Emissive>::from(["lamp"]));
        app.world_mut()
            .resource_mut::<GiSettings>()
            .emissive_strength = 400.;
        app.update();
        assert_eq!(colour(&app), LinearRgba::rgb(400., 200., 100.));
        app.world_mut()
            .resource_mut::<GiSettings>()
            .emissive_strength = 0.;
        app.update();
        assert_eq!(colour(&app), LinearRgba::rgb(0., 0., 0.));
        app.insert_resource(Tagged::<Emissive>::from([]));
        app.update();
        assert_eq!(colour(&app), LinearRgba::rgb(0., 1., 0.));
    }
}
