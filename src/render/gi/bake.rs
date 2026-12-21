//! Bake jobs: a quick coarse pass over the whole volume, or a batch of bricks at full detail. Each runs on the bake
//! thread pool, writes its probes into the shared volume and queues the bricks it changed for upload.

use std::sync::atomic::AtomicBool;

use bevy::prelude::*;

use super::{
    trace::Scene,
    volume::{SharedInner, Volume},
};

/// Quick pass spacing, in full volume probes.
const QUICK_STEP: u32 = 4;

pub(super) enum Task {
    Quick,
    /// Slots of the bricks to bake, and whether to bounce light off the volume as baked so far.
    Bricks(Vec<u32>, bool),
}

impl Task {
    /// Bakes the task into the volume and queues its bricks for upload. `false` when cancelled or the volume was
    /// replaced meanwhile.
    pub fn run(&self, scene: &Scene, shared: &SharedInner, cancel: &AtomicBool) -> bool {
        let slots = match self {
            Task::Quick => quick(scene, shared, cancel),
            Task::Bricks(list, bounce) => bricks(scene, shared, list, *bounce, cancel),
        };
        let Some(slots) = slots else {
            return false;
        };
        shared.uploads.lock().unwrap().slots.extend(slots);
        true
    }
}

/// Fills every kept probe from a coarse bake, each copying its nearest coarse one.
fn quick(scene: &Scene, shared: &SharedInner, cancel: &AtomicBool) -> Option<Vec<u32>> {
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
    Some((0..v.len() as u32).collect())
}

/// Bakes bricks at full detail.
fn bricks(
    scene: &Scene,
    shared: &SharedInner,
    slots: &[u32],
    bounce: bool,
    cancel: &AtomicBool,
) -> Option<Vec<u32>> {
    let guard = shared.volume.read().unwrap();
    let v = guard.as_ref()?;
    let serial = v.serial;
    let probe_coords: Vec<UVec3> = slots.iter().flat_map(|&s| v.brick_probes(s)).collect();
    let points: Vec<(Vec3, u32)> = probe_coords
        .iter()
        .map(|&c| (v.position(c), v.seed(c)))
        .collect();
    let probes = scene.probes(&points, bounce.then_some(v), cancel)?;
    drop(guard);
    let mut guard = shared.volume.write().unwrap();
    let v = guard.as_mut().filter(|v| v.serial == serial)?;
    v.store(&probe_coords, probes);
    Some(slots.to_vec())
}
