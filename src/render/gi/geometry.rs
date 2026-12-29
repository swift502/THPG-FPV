//! The baked scene: the map's meshes where their scenes placed them (before anything moves), with the colours and
//! tags of their materials.

use std::collections::BTreeMap;

use bevy::{
    ecs::system::SystemParam, math::Affine3A, prelude::*, world_serialization::WorldInstanceReady,
};

use super::albedo::{self, TextureMeans};
use crate::render::{puddles::Puddle, water::FlowMaterial};
use crate::world::{
    MapMaterials, MapSurface, SceneMeshes, ZoneMesh, ZoneName,
    tags::{Emissive, LowEmissive, NoGiOcclusion, Tagged},
};

struct Placement {
    entity: Entity,
    mesh: Handle<Mesh>,
    material: String,
    transform: Affine3A,
    occluder: bool,
}

/// Every loaded scene's placements by LOD shell and zone, so the atlas doesn't depend on the order they load in.
#[derive(Resource, Default)]
pub(super) struct Geometry(BTreeMap<(bool, String), Vec<Placement>>);

pub(super) fn gather_geometry(
    ready: On<WorldInstanceReady>,
    zones: Query<(&ZoneMesh, &ZoneName), With<WorldAssetRoot>>,
    scenes: SceneMeshes,
    mut geometry: ResMut<Geometry>,
) {
    let Ok((zone, name)) = zones.get(ready.entity) else {
        return;
    };
    let placements = scenes
        .of(ready.entity)
        .map(|placed| Placement {
            entity: placed.entity,
            mesh: placed.mesh.clone(),
            material: placed.material.to_owned(),
            transform: placed.transform,
            occluder: placed.occluder,
        })
        .collect();
    geometry.0.insert((zone.lod, name.0.clone()), placements);
}

/// How a surface emits: the `w` of its emission. `lightmap.wgsl` has the same values.
pub(super) mod emitter {
    pub const NONE: f32 = 0.0;
    /// From its front face.
    pub const FRONT: f32 = 1.0;
    /// From both faces.
    pub const BOTH: f32 = 2.0;
    /// From both faces, and rays pass through.
    pub const THROUGH: f32 = 3.0;
    /// Added to the above: at the low strength.
    pub const LOW: f32 = 4.0;
}

/// A mesh for the atlas, which owns it.
pub(super) struct Surface {
    pub entity: Entity,
    pub mesh: Mesh,
    pub transform: Affine3A,
    pub colour: Vec3,
    /// Linear colour, and its [`emitter`].
    pub emission: Vec4,
    /// Rays hit it.
    pub caster: bool,
    /// It has a place in the atlas.
    pub receiver: bool,
}

/// What the bake reads of the world.
#[derive(SystemParam)]
pub(super) struct RayScene<'w, 's> {
    geometry: Res<'w, Geometry>,
    surfaces: Query<'w, 's, &'static MapSurface>,
    lit_water: Query<'w, 's, (), Or<(With<MeshMaterial3d<FlowMaterial>>, With<Puddle>)>>,
    materials: MapMaterials<'w>,
    emissive: Res<'w, Tagged<Emissive>>,
    low_emissive: Res<'w, Tagged<LowEmissive>>,
    no_occlusion: Res<'w, Tagged<NoGiOcclusion>>,
    server: Res<'w, AssetServer>,
}

impl RayScene<'_, '_> {
    pub fn is_empty(&self) -> bool {
        self.geometry.0.is_empty()
    }

    /// A zone loaded, or a tag that decides which triangles are in the scene changed.
    pub fn is_changed(&self) -> bool {
        self.geometry.is_changed()
            || self.emissive.is_changed()
            || self.low_emissive.is_changed()
            || self.no_occlusion.is_changed()
    }

    /// The surfaces, casters first. `None` while a texture is still loading.
    pub fn snapshot(
        &self,
        meshes: &Assets<Mesh>,
        images: &Assets<Image>,
        textures: &mut TextureMeans,
    ) -> Option<Vec<Surface>> {
        let mut ready = Vec::new();
        for ((lod, _), placements) in &self.geometry.0 {
            for placement in placements {
                let Some(mesh) = meshes.get(&placement.mesh) else {
                    continue;
                };
                if mesh.indices().is_none() || mesh.attribute(Mesh::ATTRIBUTE_POSITION).is_none() {
                    continue;
                }
                let Ok(surface) = self.surfaces.get(placement.entity) else {
                    // Water has no surface. Sloped water and puddles only receive; other still water, far larger,
                    // stays out of the atlas.
                    if !lod && self.lit_water.contains(placement.entity) {
                        ready.push((placement, mesh, Vec3::ZERO, Vec4::ZERO, false));
                    }
                    continue;
                };
                let (base, layers) = self.materials.get(surface)?;
                let mut mean =
                    |texture: Option<&Handle<Image>>| textures.mean(texture, images, &self.server);
                let colour = albedo::base_colour(base, layers, &mut mean)?;
                let high = self.emissive.contains(&placement.material);
                let low = !high && self.low_emissive.contains(&placement.material);
                let light = if high || low {
                    albedo::tagged_emission(colour, layers)
                } else {
                    albedo::native_emission(base, &mut mean)?
                };
                let open = !placement.occluder
                    && (self.no_occlusion.contains(&placement.material)
                        || base.diffuse_transmission != 0.0
                        || matches!(
                            base.alpha_mode,
                            AlphaMode::Blend | AlphaMode::Add | AlphaMode::Premultiplied
                        ));
                let emitter = if *lod || placement.occluder || light.max_element() <= 0.0 {
                    emitter::NONE
                } else if open {
                    emitter::THROUGH
                } else if base.cull_mode.is_none() {
                    emitter::BOTH
                } else {
                    emitter::FRONT
                };
                let emits = emitter != emitter::NONE;
                let emission = if emits {
                    light.extend(emitter + if low { emitter::LOW } else { 0.0 })
                } else {
                    Vec4::ZERO
                };
                let caster = !lod && (!open || emits);
                ready.push((
                    placement,
                    mesh,
                    albedo::albedo(colour, base, layers),
                    emission,
                    caster,
                ));
            }
        }
        ready.sort_by_key(|(.., caster)| !caster);
        // the meshes are copied only once every texture is there
        Some(
            ready
                .into_iter()
                .map(|(placement, mesh, colour, emission, caster)| Surface {
                    entity: placement.entity,
                    mesh: mesh.clone(),
                    transform: placement.transform,
                    colour,
                    emission,
                    caster,
                    receiver: !placement.occluder,
                })
                .collect(),
        )
    }
}
