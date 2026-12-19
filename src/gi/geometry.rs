//! The world's triangles for the bake: each full-detail zone becomes one triangle mesh once its scene has loaded.

use std::sync::Arc;

use bevy::{math::Affine3A, prelude::*, world_serialization::WorldInstanceReady};
use parry3d::{bounding_volume::Aabb, shape::TriMesh};

use crate::world::{ShadowProxy, ZoneMesh};

/// A full-detail zone's triangles, and which mesh entity each came from (for its albedo).
pub(super) struct ZoneGeo {
    pub mesh: TriMesh,
    /// Per triangle, its mesh's index in `slots`.
    pub tri_slot: Vec<u32>,
    pub slots: Vec<Entity>,
    pub aabb: Aabb,
}

#[derive(Resource, Default)]
pub(super) struct Geometry {
    pub zones: Vec<Arc<ZoneGeo>>,
    /// Bumped as zones arrive.
    pub version: u32,
}

/// Like `drone::gather_collision`: the zone's meshes in world space, shadow proxies left out.
pub(super) fn gather_geometry(
    ready: On<WorldInstanceReady>,
    zones: Query<&ZoneMesh, With<WorldAssetRoot>>,
    children: Query<&Children>,
    nodes: Query<(&Transform, Option<&ChildOf>, Option<&Mesh3d>)>,
    proxies: Query<(), With<ShadowProxy>>,
    meshes: Res<Assets<Mesh>>,
    mut geometry: ResMut<Geometry>,
) {
    if !zones.get(ready.entity).is_ok_and(|z| !z.lod) {
        return;
    }
    let (mut vertices, mut indices, mut tri_slot, mut slots) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for entity in children.iter_descendants(ready.entity) {
        let Ok((_, _, Some(Mesh3d(mesh)))) = nodes.get(entity) else {
            continue;
        };
        if proxies.contains(entity) {
            continue;
        }
        let Some(mesh) = meshes.get(mesh) else {
            continue;
        };
        let (Some(positions), Some(mesh_indices)) = (
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|a| a.as_float3()),
            mesh.indices(),
        ) else {
            continue;
        };
        let mut affine = Affine3A::IDENTITY;
        let mut node = Some(entity);
        while let Some(e) = node
            && let Ok((transform, parent, _)) = nodes.get(e)
        {
            affine = transform.compute_affine() * affine;
            node = parent.map(ChildOf::parent);
        }
        let base = vertices.len() as u32;
        vertices.extend(positions.iter().map(|&p| affine.transform_point3(p.into())));
        let mesh_indices: Vec<u32> = mesh_indices.iter().map(|i| base + i as u32).collect();
        let before = indices.len();
        indices.extend_from_slice(mesh_indices.as_chunks::<3>().0);
        tri_slot.resize(indices.len(), slots.len() as u32);
        if indices.len() > before {
            slots.push(entity);
        }
    }
    if indices.is_empty() {
        return;
    }
    match TriMesh::new(vertices, indices) {
        Ok(mesh) => {
            let aabb = mesh.local_aabb();
            geometry.zones.push(Arc::new(ZoneGeo {
                mesh,
                tri_slot,
                slots,
                aabb,
            }));
            geometry.version += 1;
        }
        Err(e) => warn!("GI geometry: {e:?}"),
    }
}
