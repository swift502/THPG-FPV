//! Material keys tagged with 3 in inspection. The same strength lights the
//! visible surface and drives the lightmap, including additive glow panels.

use std::collections::{HashMap, HashSet};

use bevy::{gltf::GltfMaterialName, prelude::*};

use super::{EmissiveMaterials, GiSettings};
use crate::{
    render::layers::{BlendLayered, BlendStandard, LayeredMaterial},
    world::{MapSurface, Unlit},
};

/// Preserve any original emission when a dev tag is removed.
#[derive(Clone)]
pub(super) struct Original {
    colour: LinearRgba,
    texture: Option<Handle<Image>>,
    exposure: f32,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply(
    tags: Res<EmissiveMaterials>,
    settings: Res<GiSettings>,
    unlit: Res<Unlit>,
    surfaces: Query<(&GltfMaterialName, &MapSurface)>,
    added: Query<(), Added<MapSurface>>,
    mut originals: Local<HashMap<MapSurface, Original>>,
    mut standard: ResMut<Assets<StandardMaterial>>,
    mut layered: ResMut<Assets<LayeredMaterial>>,
    mut blends: ResMut<Assets<BlendStandard>>,
    mut blend_layers: ResMut<Assets<BlendLayered>>,
) {
    if !tags.is_changed() && !settings.is_changed() && !unlit.is_changed() && added.is_empty() {
        return;
    }
    let mut seen = HashSet::new();
    for (name, &surface) in &surfaces {
        let tagged = tags.0.contains(&name.0);
        if (!tagged && !originals.contains_key(&surface)) || !seen.insert(surface) {
            continue;
        }
        let mut update = |mat: &mut StandardMaterial| {
            if name.0.starts_with("glow_") {
                mat.unlit = unlit.0 || !tagged;
            }
            if tagged {
                originals.entry(surface).or_insert_with(|| Original {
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
            } else if let Some(old) = originals.remove(&surface) {
                mat.emissive = old.colour;
                mat.emissive_texture = old.texture;
                mat.emissive_exposure_weight = old.exposure;
            }
        };
        match surface {
            MapSurface::Standard(id) => {
                if let Some(mut mat) = standard.get_mut(id) {
                    update(&mut mat);
                }
            }
            MapSurface::Layered(id) => {
                if let Some(mut mat) = layered.get_mut(id) {
                    update(&mut mat.base);
                }
            }
            MapSurface::BlendStandard(id) => {
                if let Some(mut mat) = blends.get_mut(id) {
                    update(&mut mat.base);
                }
            }
            MapSurface::BlendLayered(id) => {
                if let Some(mut mat) = blend_layers.get_mut(id) {
                    update(&mut mat.base.base);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_emission_tracks_strength_and_restores_material() {
        let mut app = App::new();
        app.init_resource::<EmissiveMaterials>()
            .init_resource::<GiSettings>()
            .insert_resource(Unlit(false))
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<LayeredMaterial>>()
            .init_resource::<Assets<BlendStandard>>()
            .init_resource::<Assets<BlendLayered>>()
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
            MapSurface::Standard(handle.id()),
        ));
        let colour = |app: &App| {
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(&handle)
                .unwrap()
                .emissive
        };
        app.world_mut()
            .resource_mut::<EmissiveMaterials>()
            .0
            .insert("lamp".into());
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
        app.world_mut()
            .resource_mut::<EmissiveMaterials>()
            .0
            .clear();
        app.update();
        assert_eq!(colour(&app), LinearRgba::rgb(0., 1., 0.));
    }
}
