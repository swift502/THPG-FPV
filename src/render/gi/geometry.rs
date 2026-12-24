//! The world's triangles for the bake: each full-detail zone becomes one triangle mesh once its scene has loaded.
//! LOD shells are kept too, as plain triangles: they aren't traced against, but they draw, so the volume needs
//! probes around them ([`occupancy`]).

use std::sync::Arc;

use bevy::{math::Affine3A, prelude::*, world_serialization::WorldInstanceReady};
use parry3d::{bounding_volume::Aabb, shape::TriMesh};
use rayon::prelude::*;

use crate::world::{ShadowProxy, ZoneMesh, ZoneName};

/// A full-detail zone's triangles, and which mesh entity each came from (for its albedo).
pub(super) struct ZoneGeo {
    pub name: String,
    pub mesh: TriMesh,
    /// Per triangle, its mesh's index in `slots`.
    pub tri_slot: Vec<u32>,
    pub slots: Vec<Entity>,
    pub aabb: Aabb,
}

/// A LOD shell's triangles in world space.
pub(super) struct Shell {
    pub triangles: Vec<[Vec3; 3]>,
    pub aabb: Aabb,
}

#[derive(Resource, Default, Clone)]
pub(super) struct Geometry {
    pub zones: Vec<Arc<ZoneGeo>>,
    pub shells: Vec<Arc<Shell>>,
    /// Bumped as zones and shells arrive.
    pub version: u32,
}

impl Geometry {
    /// Every triangle that draws: full detail and LOD shells.
    fn triangles(&self) -> impl ParallelIterator<Item = [Vec3; 3]> + '_ {
        let zones = self.zones.par_iter().flat_map_iter(|z| {
            let v = z.mesh.vertices();
            z.mesh
                .indices()
                .iter()
                .map(move |t| t.map(|i| Vec3::from(v[i as usize])))
        });
        let shells = self
            .shells
            .par_iter()
            .flat_map_iter(|s| s.triangles.iter().copied());
        zones.chain(shells)
    }

    /// The bounds of everything that draws; `None` before anything has loaded.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let boxes = self
            .zones
            .iter()
            .map(|z| z.aabb)
            .chain(self.shells.iter().map(|s| s.aabb));
        boxes.fold(None, |acc, b| {
            let (lo, hi) = (Vec3::from(b.mins), Vec3::from(b.maxs));
            Some(acc.map_or((lo, hi), |(a, c): (Vec3, Vec3)| (a.min(lo), c.max(hi))))
        })
    }
}

/// Which bricks of `brick`? probes, on the grid at `min` with `spacing`, hold a probe that lights some surface: one
/// of the 8 around a point of a triangle, allowing for the shader's quarter-probe bias along the normal. Per brick,
/// X fastest.
pub(super) fn occupancy(
    geometry: &Geometry,
    min: Vec3,
    spacing: f32,
    bricks: UVec3,
    brick: u32,
) -> Vec<bool> {
    let dims = (bricks * brick).as_ivec3();
    let n = (bricks.x * bricks.y * bricks.z) as usize;
    geometry
        .triangles()
        .fold(
            || vec![false; n],
            |mut occupied, [a, b, c]| {
                // points no further apart than half a probe
                let edge = (b - a).length().max((c - a).length()).max((c - b).length());
                let k = (edge / (0.5 * spacing)).ceil().max(1.0) as u32;
                for i in 0..=k {
                    for j in 0..=k - i {
                        let p =
                            a + (b - a) * (i as f32 / k as f32) + (c - a) * (j as f32 / k as f32);
                        let f = (p - min) / spacing - 0.5;
                        let lo = (f - 0.25).floor().as_ivec3().clamp(IVec3::ZERO, dims - 1);
                        let hi = ((f + 0.25).floor().as_ivec3() + 1).clamp(IVec3::ZERO, dims - 1);
                        let (lo, hi) = (lo.as_uvec3() / brick, hi.as_uvec3() / brick);
                        for z in lo.z..=hi.z {
                            for y in lo.y..=hi.y {
                                for x in lo.x..=hi.x {
                                    occupied[(x + bricks.x * (y + bricks.y * z)) as usize] = true;
                                }
                            }
                        }
                    }
                }
                occupied
            },
        )
        .reduce(
            || vec![false; n],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(a, b)| *a |= b);
                a
            },
        )
}

/// Like `drone::gather_collision`: the zone's meshes in world space, shadow proxies left out.
pub(super) fn gather_geometry(
    ready: On<WorldInstanceReady>,
    zones: Query<(&ZoneMesh, &ZoneName), With<WorldAssetRoot>>,
    children: Query<&Children>,
    nodes: Query<(&Transform, Option<&ChildOf>, Option<&Mesh3d>)>,
    proxies: Query<(), With<ShadowProxy>>,
    meshes: Res<Assets<Mesh>>,
    mut geometry: ResMut<Geometry>,
) {
    let Ok((&ZoneMesh { lod }, name)) = zones.get(ready.entity) else {
        return;
    };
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
    if lod {
        let triangles: Vec<[Vec3; 3]> = indices
            .iter()
            .map(|t| t.map(|i| vertices[i as usize]))
            .collect();
        let aabb = Aabb::from_points(vertices.iter().copied());
        geometry.shells.push(Arc::new(Shell { triangles, aabb }));
        geometry.version += 1;
        return;
    }
    match TriMesh::new(vertices, indices) {
        Ok(mesh) => {
            let aabb = mesh.local_aabb();
            geometry.zones.push(Arc::new(ZoneGeo {
                name: name.0.clone(),
                mesh,
                tri_slot,
                slots,
                aabb,
            }));
            // Coincident surfaces must break ray hit ties the same way regardless of load order.
            geometry.zones.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            geometry.version += 1;
        }
        Err(e) => warn!("GI geometry: {e:?}"),
    }
}
