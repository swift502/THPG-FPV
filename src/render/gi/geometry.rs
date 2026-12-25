//! Snapshot placements before any animated transforms change. Sort the scenes
//! independently of asset load order to reproduce the same lightmap on replay.

use super::albedo::{Materials, TextureCache};
use crate::world::{ShadowProxy, TunnelShell, ZoneMesh, ZoneName};
use bevy::{math::Affine3A, prelude::*, world_serialization::WorldInstanceReady};

struct Placement {
    entity: Entity,
    mesh: Handle<Mesh>,
    transform: Affine3A,
    shell: bool,
}

#[derive(Resource, Default)]
pub(super) struct Geometry {
    scenes: std::collections::BTreeMap<(bool, String), Vec<Placement>>,
    pub version: u32,
}

pub(super) struct Surface {
    pub entity: Entity,
    pub mesh: Mesh,
    pub transform: Affine3A,
    pub colour: Vec3,
    pub emission: Vec4,
    pub caster: bool,
    pub receiver: bool,
}

impl Geometry {
    pub fn snapshot(
        &self,
        meshes: &Assets<Mesh>,
        materials: &Materials,
        images: &Assets<Image>,
        cache: &mut TextureCache,
        emissive: &super::EmissiveMaterials,
        no_occlusion: &super::NoGiOcclusion,
    ) -> Option<Vec<Surface>> {
        let mut ready = Vec::new();
        for ((lod, _), scene) in &self.scenes {
            for p in scene {
                let Some(mesh) = meshes.get(&p.mesh) else {
                    continue;
                };
                if mesh.indices().is_none() || mesh.attribute(Mesh::ATTRIBUTE_POSITION).is_none() {
                    continue;
                }
                let Some(name) = materials.name(p.entity) else {
                    continue; // Water has its own shader.
                };
                let (base, light, colour) =
                    materials.surface(images, p.entity, cache, emissive.0.contains(name))?;
                // Omit tagged surfaces from the ray scene unless they emit.
                // Emitting cards use the existing pass-through hit mode.
                let transparent = !p.shell
                    && (no_occlusion.0.contains(name)
                        || base.diffuse_transmission != 0.0
                        || matches!(
                            base.alpha_mode,
                            AlphaMode::Blend | AlphaMode::Add | AlphaMode::Premultiplied
                        ));
                let emission = if !lod && !p.shell && light.max_element() > 0.0 {
                    let mode = if transparent {
                        3.0
                    } else if base.cull_mode.is_none() {
                        2.0
                    } else {
                        1.0
                    };
                    light.extend(mode)
                } else {
                    Vec4::ZERO
                };
                let caster = !lod && (!transparent || emission.w != 0.0);
                ready.push((p, mesh, colour, emission, caster));
            }
        }
        // Clone only after all the albedo textures are ready.
        ready.sort_by_key(|(_, _, _, _, caster)| !*caster);
        Some(
            ready
                .into_iter()
                .map(|(p, mesh, colour, emission, caster)| Surface {
                    entity: p.entity,
                    mesh: mesh.clone(),
                    transform: p.transform,
                    colour,
                    emission,
                    caster,
                    receiver: !p.shell,
                })
                .collect(),
        )
    }
}

pub(super) fn gather_geometry(
    ready: On<WorldInstanceReady>,
    zones: Query<(&ZoneMesh, &ZoneName), With<WorldAssetRoot>>,
    children: Query<&Children>,
    nodes: Query<(
        &Transform,
        Option<&ChildOf>,
        Option<&Mesh3d>,
        Has<TunnelShell>,
    )>,
    proxies: Query<(), With<ShadowProxy>>,
    mut geometry: ResMut<Geometry>,
) {
    let Ok((zone, name)) = zones.get(ready.entity) else {
        return;
    };
    let mut scene = Vec::new();
    for entity in children.iter_descendants(ready.entity) {
        let Ok((_, _, Some(Mesh3d(mesh)), shell)) = nodes.get(entity) else {
            continue;
        };
        if proxies.contains(entity) {
            continue;
        }
        let mut transform = Affine3A::IDENTITY;
        let mut node = Some(entity);
        while let Some(e) = node
            && let Ok((local, parent, _, _)) = nodes.get(e)
        {
            transform = local.compute_affine() * transform;
            node = parent.map(ChildOf::parent);
        }
        scene.push(Placement {
            entity,
            mesh: mesh.clone(),
            transform,
            shell,
        });
    }
    geometry.scenes.insert((zone.lod, name.0.clone()), scene);
    geometry.version += 1;
}
