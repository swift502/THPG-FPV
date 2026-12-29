//! The world's collision, for libfpv: static triangles from every full-detail zone's meshes, minus occluders, the
//! [`NoCollision`] materials and, with the menu's Wire collision off, the [`Wire`] ones, handed over on a worker thread
//! whenever they change (loading takes about a second per million triangles). Each world segment has its own material,
//! switched off while [`crate::world::zones`] has the segment off.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Instant,
};

use bevy::{
    ecs::schedule::ScheduleConfigs, ecs::system::ScheduleSystem, prelude::*,
    world_serialization::WorldInstanceReady,
};

use crate::{
    fpv::{self, Fpv},
    world::{
        SceneMeshes, ZoneMesh, ZoneName,
        tags::{NoCollision, Tagged, Wire},
        zones::{Segments, ZoneCollision},
    },
};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Collision>()
        .init_resource::<DroneSettings>()
        .add_observer(zone_loaded);
}

/// Keeps libfpv's world up to date. `drone` runs it, before the drone moves.
pub(super) fn update() -> ScheduleConfigs<ScheduleSystem> {
    (gather, load, zone_materials).chain()
}

/// A world change waits this long for more before collision reloads, seconds.
const RELOAD_DELAY: f64 = 1.0;
/// How far below the camera the drone finds ground to launch from, metres.
const LAUNCH_DROP: f32 = 300.0;

/// Held around host-thread libfpv calls that touch the drone or the world, so loading collision
/// on its worker thread never overlaps them.
pub(super) static SIM: Mutex<()> = Mutex::new(());

/// The menu's drone settings.
#[derive(Resource, Default)]
pub struct DroneSettings {
    /// [`Wire`] materials collide (off by default).
    pub wire_collision: bool,
}

/// On a full-detail zone root whose scene has loaded.
#[derive(Component)]
struct ZoneLoaded;

fn zone_loaded(
    ready: On<WorldInstanceReady>,
    mut commands: Commands,
    zones: Query<&ZoneMesh, With<WorldAssetRoot>>,
) {
    if zones.get(ready.entity).is_ok_and(|z| !z.lod) {
        commands.entity(ready.entity).insert(ZoneLoaded);
    }
}

/// One zone's collision triangles, world space.
struct ZoneTriangles {
    positions: Arc<Vec<f32>>,
    indices: Arc<Vec<u32>>,
    material: u8,
}

/// The world's collision triangles and their loading into libfpv.
#[derive(Resource, Default)]
pub struct Collision {
    zones: HashMap<Entity, ZoneTriangles>,
    /// When the triangles last changed without libfpv having them yet.
    changed: Option<f64>,
    job: Option<JoinHandle<()>>,
    /// libfpv has had the world at least once.
    loaded: bool,
}

impl Collision {
    /// Whether libfpv has had the world at least once.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// The highest ground at most [`LAUNCH_DROP`] below `origin`.
    pub fn ground_below(&self, zones: &ZoneCollision, origin: Vec3) -> Option<Vec3> {
        let p = origin.xz();
        let mut best: Option<f32> = None;
        for zone in self.zones.values() {
            if zone.material > 0 && !zones.0.get(zone.material as usize - 1).is_none_or(|c| *c) {
                continue;
            }
            let vertex = |i: u32| {
                let i = i as usize * 3;
                Vec3::from_slice(&zone.positions[i..i + 3])
            };
            for &[a, b, c] in zone.indices.as_chunks().0 {
                let [a, b, c] = [vertex(a), vertex(b), vertex(c)];
                let (a2, b2, c2) = (a.xz(), b.xz(), c.xz());
                if p.cmplt(a2.min(b2).min(c2)).any() || p.cmpgt(a2.max(b2).max(c2)).any() {
                    continue;
                }
                // barycentric coordinates in the horizontal plane
                let area = (b2 - a2).perp_dot(c2 - a2);
                if area.abs() < 1e-9 {
                    continue;
                }
                let u = (b2 - p).perp_dot(c2 - p) / area;
                let v = (c2 - p).perp_dot(a2 - p) / area;
                let w = 1.0 - u - v;
                if u < 0.0 || v < 0.0 || w < 0.0 {
                    continue;
                }
                let y = a.y * u + b.y * v + c.y * w;
                if y <= origin.y && y >= origin.y - LAUNCH_DROP && best.is_none_or(|b| y > b) {
                    best = Some(y);
                }
            }
        }
        best.map(|y| Vec3::new(origin.x, y, origin.z))
    }
}

/// Full-detail zones collide; LOD shells, occluders, the [`NoCollision`] materials and, with wire collision off,
/// the [`Wire`] ones don't. Each zone becomes one triangle list, rebuilt when the tags or the setting change.
fn gather(
    time: Res<Time<Real>>,
    mut collision: ResMut<Collision>,
    no_collision: Res<Tagged<NoCollision>>,
    wires: Res<Tagged<Wire>>,
    settings: Res<DroneSettings>,
    added: Query<Entity, Added<ZoneLoaded>>,
    loaded: Query<Entity, With<ZoneLoaded>>,
    names: Query<&ZoneName>,
    segments: Res<Segments>,
    scenes: SceneMeshes,
    meshes: Res<Assets<Mesh>>,
) {
    let roots: Vec<Entity> =
        if no_collision.is_changed() || wires.is_changed() || settings.is_changed() {
            loaded.iter().collect()
        } else {
            added.iter().collect()
        };
    if roots.is_empty() {
        return;
    }
    let solid = |material: &str| {
        !no_collision.contains(material) && (settings.wire_collision || !wires.contains(material))
    };
    for root in roots {
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        for placed in scenes.of(root) {
            if placed.occluder || !solid(placed.material) {
                continue;
            }
            let Some(mesh) = meshes.get(placed.mesh) else {
                continue;
            };
            let (Some(mesh_positions), Some(mesh_indices)) = (
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    .and_then(|a| a.as_float3()),
                mesh.indices(),
            ) else {
                continue;
            };
            let base = (positions.len() / 3) as u32;
            positions.extend(
                mesh_positions
                    .iter()
                    .flat_map(|&p| placed.transform.transform_point3(p.into()).to_array()),
            );
            indices.extend(mesh_indices.iter().map(|i| base + i as u32));
        }
        indices.truncate(indices.len() / 3 * 3);
        if indices.is_empty() {
            collision.zones.remove(&root);
            continue;
        }
        let segment = names.get(root).ok().and_then(|n| segments.of(&n.0));
        collision.zones.insert(
            root,
            ZoneTriangles {
                positions: Arc::new(positions),
                indices: Arc::new(indices),
                material: segment.map_or(0, segment_material),
            },
        );
    }
    collision.changed = Some(time.elapsed_secs_f64());
}

/// Hands the world to libfpv once it has stopped changing for [`RELOAD_DELAY`].
fn load(fpv: Res<Fpv>, time: Res<Time<Real>>, mut collision: ResMut<Collision>) {
    if collision.job.as_ref().is_some_and(JoinHandle::is_finished) {
        let _ = collision.job.take().unwrap().join();
        collision.loaded = true;
    }
    let Some(api) = fpv.api() else {
        return;
    };
    let Some(changed) = collision.changed else {
        return;
    };
    if collision.job.is_some() || time.elapsed_secs_f64() - changed < RELOAD_DELAY {
        return;
    }
    collision.changed = None;
    let zones: Vec<_> = collision
        .zones
        .values()
        .map(|z| (z.positions.clone(), z.indices.clone(), z.material))
        .collect();
    collision.job = Some(std::thread::spawn(move || {
        let meshes: Vec<fpv::FpvMesh> = zones
            .iter()
            .map(|(positions, indices, material)| fpv::FpvMesh {
                positions: positions.as_ptr(),
                vertex_count: (positions.len() / 3) as u32,
                vertex_stride: 0,
                indices: indices.as_ptr(),
                triangle_count: (indices.len() / 3) as u32,
                materials: std::ptr::null(),
                material: *material,
            })
            .collect();
        let triangles: usize = zones.iter().map(|z| z.1.len() / 3).sum();
        let _sim = SIM.lock().unwrap_or_else(|e| e.into_inner());
        let start = Instant::now();
        // SAFETY: the meshes point into `zones`, alive until the call returns (libfpv copies them)
        let result = unsafe { (api.static_surfaces_load)(meshes.as_ptr(), meshes.len() as u32) };
        if fpv::check("loading collision", result) {
            info!(
                "libfpv collision: {triangles} triangles in {} zones, {:.1} s",
                zones.len(),
                start.elapsed().as_secs_f32()
            );
        }
    }));
}

/// A world segment's collision material.
fn segment_material(segment: usize) -> u8 {
    segment as u8 + 1
}

/// Segments that are off stop colliding.
fn zone_materials(fpv: Res<Fpv>, zones: Res<ZoneCollision>, mut applied: Local<Option<Vec<bool>>>) {
    let Some(api) = fpv.api() else {
        return;
    };
    for (segment, &collides) in zones.0.iter().enumerate() {
        if applied.as_ref().and_then(|a| a.get(segment)) == Some(&collides) {
            continue;
        }
        let material = fpv::Material {
            restitution: 0.2,
            friction: 0.55,
            flags: if collides {
                0
            } else {
                fpv::MATERIAL_NO_COLLISION
            },
        };
        fpv::check("zone material", unsafe {
            (api.material_set)(segment_material(segment), &material)
        });
    }
    *applied = Some(zones.0.clone());
}
