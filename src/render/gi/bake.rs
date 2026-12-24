//! The coarse preview and full-detail passes. Each pass reads the last complete volume and writes
//! a separate one so neither bounced light nor the fill across walls depends on batch boundaries.

use std::{ops::Range, sync::atomic::AtomicBool};

use bevy::prelude::*;

use super::{
    trace::Scene,
    volume::{SharedInner, Volume},
};

/// Quick pass spacing, in full volume probes.
const QUICK_STEP: u32 = 4;

#[derive(Clone)]
pub(super) enum Task {
    Quick,
    /// Slots of the bricks to bake, and whether to bounce light off the previous pass.
    Bricks(Range<u32>, bool),
}

impl Task {
    /// Keep the partial pass between jobs. Only completed passes reach the renderer.
    pub fn run(
        &self,
        scene: &Scene,
        shared: &SharedInner,
        pending: &mut Option<Volume>,
        cancel: &AtomicBool,
    ) -> bool {
        let slots = match self {
            Task::Quick => quick(scene, shared, cancel),
            Task::Bricks(slots, bounce) => {
                bricks(scene, shared, pending, slots.clone(), *bounce, cancel)
            }
        };
        let Some(slots) = slots else {
            return false;
        };
        if !slots.is_empty() {
            shared.uploads.lock().unwrap().slots.extend(slots);
        }
        true
    }
}

/// Fills every kept probe from a coarse bake, each copying its nearest coarse one.
fn quick(scene: &Scene, shared: &SharedInner, cancel: &AtomicBool) -> Option<Range<u32>> {
    let (mut low, k, serial) = {
        let guard = shared.volume.read().unwrap();
        let v = guard.as_ref()?;
        // one coarse probe per k^3 probes, in the coarse bricks over kept bricks
        let k = QUICK_STEP;
        let bricks = (v.bricks + k - 1) / k;
        let mut occupied = vec![false; (bricks.x * bricks.y * bricks.z) as usize];
        for &b in &v.list {
            let b = b / k;
            occupied[(b.x + bricks.x * (b.y + bricks.y * b.z)) as usize] = true;
        }
        let low = Volume::new(v.min, v.spacing * k as f32, bricks, &occupied, v.serial)?;
        (low, k, v.serial)
    };
    let low_coords: Vec<UVec3> = low.probes().collect();
    {
        let guard = shared.volume.read().unwrap();
        let v = guard.as_ref().filter(|v| v.serial == serial)?;
        let dims = v.dims();
        // each sits on the full volume's probe nearest its centre, and takes that probe's seed
        let points: Vec<(Vec3, u32)> = low_coords
            .iter()
            .map(|&c| {
                let f = (c * k + k / 2).min(dims - 1);
                (v.position(f), v.seed(f))
            })
            .collect();
        drop(guard);
        let probes = scene.probes(&points, None, cancel)?;
        low.store(&low_coords, probes);
        low.fill();
    }
    let mut guard = shared.volume.write().unwrap();
    let v = guard.as_mut().filter(|v| v.serial == serial)?;
    // copied probes sit elsewhere than their source, so their moments mean nothing: always visible
    let r = scene.range;
    let far = Vec4::new(r, r * r, r, r * r);
    let all: Vec<UVec3> = v.probes().collect();
    for c in all {
        let mut probe = low.faces(c / k).unwrap_or_default();
        probe[6..].fill(far);
        v.set(c, &probe);
    }
    v.validate_all();
    Some(0..v.len() as u32)
}

/// Bakes bricks at full detail.
fn bricks(
    scene: &Scene,
    shared: &SharedInner,
    pending: &mut Option<Volume>,
    slots: Range<u32>,
    bounce: bool,
    cancel: &AtomicBool,
) -> Option<Range<u32>> {
    let guard = shared.volume.read().unwrap();
    let v = guard.as_ref()?;
    let serial = v.serial;
    let count = v.len() as u32;
    let last = slots.end == count;
    let coords: Vec<_> = slots.flat_map(|s| v.brick_probes(s)).collect();
    let points: Vec<_> = coords.iter().map(|&c| (v.position(c), v.seed(c))).collect();
    let probes = scene.probes(&points, bounce.then_some(v), cancel)?;
    let next = pending.get_or_insert_with(|| v.clone());
    drop(guard);
    next.store(&coords, probes);
    if !last {
        return Some(0..0);
    }
    next.fill();
    let mut guard = shared.volume.write().unwrap();
    let v = guard.as_mut().filter(|v| v.serial == serial)?;
    *v = pending.take()?;
    Some(0..count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{
        gi::{GiSettings, geometry::ZoneGeo},
        sky::SunAngles,
    };
    use parry3d::shape::TriMesh;
    use std::sync::Arc;

    #[test]
    fn bounces_and_wall_fill_are_independent_of_batches_and_preview() {
        // A wall just inside brick zero. Hits from brick one sample brick zero.
        let mesh = TriMesh::new(
            vec![
                Vec3::new(3.75, -10., -10.),
                Vec3::new(3.75, 20., -10.),
                Vec3::new(3.75, -10., 20.),
            ],
            vec![[0, 1, 2]],
        )
        .unwrap();
        let zone = ZoneGeo {
            name: "wall".into(),
            aabb: mesh.local_aabb(),
            mesh,
            slots: vec![Entity::PLACEHOLDER],
            tri_slot: vec![0],
        };
        let scene = Scene::new(
            vec![Arc::new(zone)],
            vec![Arc::new(vec![Vec3::splat(0.7)])],
            SunAngles::DEFAULT,
            &GiSettings {
                backfaces: 0.9,
                ..default()
            },
            Vec3::ONE,
        );
        let bake = |split: bool| {
            let shared = SharedInner::default();
            let grid = UVec3::new(2, 1, 1);
            let volume = Volume::new(Vec3::ZERO, Vec3::ONE, grid, &[true; 2], 1).unwrap();
            *shared.volume.write().unwrap() = Some(volume);
            let mut pending = None;
            let cancel = AtomicBool::new(false);
            let mut run = |task: Task| assert!(task.run(&scene, &shared, &mut pending, &cancel));
            if split {
                run(Task::Quick);
            }
            let contents = || shared.volume.read().unwrap().as_ref().unwrap().contents();
            let mut passes = Vec::new();
            for bounce in [false, true, true] {
                if split {
                    let before = contents();
                    run(Task::Bricks(0..1, bounce));
                    assert_eq!(contents(), before);
                    run(Task::Bricks(1..2, bounce));
                } else {
                    run(Task::Bricks(0..2, bounce));
                }
                passes.push(contents());
            }
            assert_ne!(passes[0], passes[1]);
            passes
        };
        assert_eq!(bake(false), bake(true));
    }
}
