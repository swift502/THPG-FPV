//! Bake jobs: a quick sparse pass over the whole volume, or a batch of bricks at full detail. Each runs on the bake
//! thread pool, writes its probes into the shared volume and queues the boxes it changed for upload.

use std::sync::atomic::AtomicBool;

use bevy::prelude::*;

use super::{
    trace::Scene,
    volume::{SharedInner, Volume, coords},
};

/// Probes per brick side: the unit of baking and uploading.
pub(super) const BRICK: u32 = 16;
/// Probes baked by the quick first pass.
const QUICK_PROBES: f32 = 200_000.0;

pub(super) enum Task {
    Quick,
    /// Bricks to bake, and whether to bounce light off the volume as baked so far.
    Bricks(Vec<UVec3>, bool),
}

impl Task {
    /// Bakes the task into the volume and queues its boxes for upload. `false` when cancelled or the volume was
    /// replaced meanwhile.
    pub fn run(&self, scene: &Scene, shared: &SharedInner, cancel: &AtomicBool) -> bool {
        let boxes = match self {
            Task::Quick => quick(scene, shared, cancel).map(|b| vec![b]),
            Task::Bricks(list, bounce) => bricks(scene, shared, list, *bounce, cancel),
        };
        let Some(boxes) = boxes else {
            return false;
        };
        shared.uploads.lock().unwrap().boxes.extend(boxes);
        true
    }
}

/// Fills the whole volume from a sparse bake, each probe copying its nearest baked one.
fn quick(scene: &Scene, shared: &SharedInner, cancel: &AtomicBool) -> Option<[UVec3; 2]> {
    let (min, spacing, dims, serial) = {
        let guard = shared.volume.read().unwrap();
        let v = guard.as_ref()?;
        (v.min, v.spacing, v.dims, v.serial)
    };
    // one low-detail probe per k³ probes
    let k = ((dims.x * dims.y * dims.z) as f32 / QUICK_PROBES)
        .cbrt()
        .ceil()
        .max(1.0) as u32;
    let mut low = Volume::new(min, spacing * k as f32, (dims + k - 1) / k, serial);
    let low_coords: Vec<UVec3> = coords(UVec3::ZERO, low.dims).collect();
    // each sits on the full volume's probe nearest its centre, and takes that probe's seed
    let points: Vec<(Vec3, u32)> = low_coords
        .iter()
        .map(|&c| {
            let f = (c * k + k / 2).min(dims - 1);
            let position = min + (f.as_vec3() + 0.5) * spacing;
            (position, f.x + dims.x * (f.y + dims.y * f.z))
        })
        .collect();
    let probes = scene.probes(&points, None, cancel)?;
    low.store(&low_coords, probes);
    let mut guard = shared.volume.write().unwrap();
    let v = guard.as_mut().filter(|v| v.serial == serial)?;
    // copied probes sit elsewhere than their source, so their moments mean nothing: always visible
    let r = scene.range;
    let far = Vec4::new(r, r * r, r, r * r);
    for c in coords(UVec3::ZERO, dims) {
        let mut probe = low.faces(c / k);
        probe[6..].fill(far);
        v.set(c, &probe);
    }
    v.valid.fill(true);
    Some([UVec3::ZERO, dims])
}

/// Bakes bricks at full detail.
fn bricks(
    scene: &Scene,
    shared: &SharedInner,
    bricks: &[UVec3],
    bounce: bool,
    cancel: &AtomicBool,
) -> Option<Vec<[UVec3; 2]>> {
    let guard = shared.volume.read().unwrap();
    let v = guard.as_ref()?;
    let serial = v.serial;
    let boxes: Vec<[UVec3; 2]> = bricks
        .iter()
        .map(|&b| [b * BRICK, ((b + 1) * BRICK).min(v.dims)])
        .collect();
    let probe_coords: Vec<UVec3> = boxes.iter().flat_map(|&[lo, hi]| coords(lo, hi)).collect();
    let points: Vec<(Vec3, u32)> = probe_coords
        .iter()
        .map(|&c| (v.position(c), v.index(c) as u32))
        .collect();
    let probes = scene.probes(&points, bounce.then_some(v), cancel)?;
    drop(guard);
    let mut guard = shared.volume.write().unwrap();
    let v = guard.as_mut().filter(|v| v.serial == serial)?;
    v.store(&probe_coords, probes);
    Some(boxes)
}
