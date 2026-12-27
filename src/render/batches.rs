//! Draw grouping in the active 3D views, sampled once a second in a profiling run.

use std::{
    any::TypeId,
    collections::HashSet,
    time::{Duration, Instant},
};

use bevy::{
    core_pipeline::{
        core_3d::{AlphaMask3d, Opaque3d, Transparent3d},
        prepass::{AlphaMask3dPrepass, Opaque3dPrepass},
    },
    pbr::{RenderMeshInstances, Shadow},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        batching::gpu_preprocessing::{SceneUnpackingBuffers, SceneUnpackingBuffersKey},
        render_phase::{ViewBinnedRenderPhases, ViewSortedRenderPhases},
    },
};

pub fn plugin(app: &mut App) {
    app.sub_app_mut(RenderApp).add_systems(
        Render,
        log_batches
            .after(RenderSystems::Prepare)
            .before(RenderSystems::Render),
    );
}

#[allow(clippy::too_many_arguments)]
fn log_batches(
    opaque: Res<ViewBinnedRenderPhases<Opaque3d>>,
    mask: Res<ViewBinnedRenderPhases<AlphaMask3d>>,
    pre: Res<ViewBinnedRenderPhases<Opaque3dPrepass>>,
    cut: Res<ViewBinnedRenderPhases<AlphaMask3dPrepass>>,
    sun: Res<ViewBinnedRenderPhases<Shadow>>,
    blend: Res<ViewSortedRenderPhases<Transparent3d>>,
    buffers: Res<SceneUnpackingBuffers>,
    meshes: Res<RenderMeshInstances>,
    mut last: Local<Option<Instant>>,
) {
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
        return;
    }
    *last = Some(Instant::now());
    // Each phase has a different batch key type, with the same four grouping fields.
    macro_rules! count {
        ($phases:expr, $ty:ty) => {
            for (view, phase) in $phases.iter() {
                let key = SceneUnpackingBuffersKey {
                    phase: TypeId::of::<$ty>(),
                    view: *view,
                };
                let Some(b) = buffers.view_phase_buffers.get(&key) else {
                    continue;
                };
                let jobs = b.indexed_unpacking_jobs.iter().chain(&b.non_indexed_unpacking_jobs);
                let bins: u32 = jobs.clone().map(|j| j.bin_count).sum();
                let instances: u32 = jobs.clone().map(|j| j.mesh_instance_count).sum();
                let singles = jobs.clone().filter(|j| j.bin_count == 1).count();
                let calls = jobs.count();
                let keys = phase.multidrawable_meshes.keys();
                let pipelines = unique(keys.clone().map(|k| k.pipeline));
                let groups = unique(keys.clone().map(|k| (k.draw_function, k.material_bind_group_index)));
                let pairs = unique(keys.clone().map(|k| (k.pipeline, k.draw_function, k.material_bind_group_index)));
                let slabs = unique(keys.map(|k| k.slabs));
                let other = phase.batchable_meshes.len() + phase.unbatchable_meshes.len();
                info!(
                    "{} instances={instances} bins={bins} multi={calls} single_bin={singles} \
                     pipelines={pipelines} material_groups={groups} pipeline_material_pairs={pairs} \
                     slab_pairs={slabs} other_bins={other}",
                    stringify!($ty)
                );
            }
        };
    }
    count!(opaque, Opaque3d);
    count!(mask, AlphaMask3d);
    count!(pre, Opaque3dPrepass);
    count!(cut, AlphaMask3dPrepass);
    count!(sun, Shadow);
    // Walk the same batch ranges as SortedRenderPhase::render_range.
    for phase in blend.values() {
        let mut draws = 0;
        let mut groups = HashSet::new();
        let mut assets = HashSet::new();
        let mut pipelines = HashSet::new();
        let mut previous = None;
        let mut switches = 0;
        let mut items = phase.items.values();
        while let Some(item) = items.next() {
            if item.batch_range.is_empty() {
                continue;
            }
            draws += 1;
            pipelines.insert(item.pipeline);
            if let Some(data) = meshes.render_mesh_queue_data(item.entity.1) {
                let key = (item.draw_function, data.material_bindings_index().group);
                groups.insert(key);
                assets.insert(data.mesh_asset_id());
                if previous != Some(key) {
                    switches += 1;
                    previous = Some(key);
                }
            }
            for _ in 1..item.batch_range.len() {
                items.next();
            }
        }
        info!(
            "Transparent3d entries={} draws={draws} meshes={} pipelines={} material_groups={} material_runs={switches}",
            phase.items.len(),
            assets.len(),
            pipelines.len(),
            groups.len()
        );
    }
}

fn unique<T: Eq + std::hash::Hash>(values: impl Iterator<Item = T>) -> usize {
    values.collect::<HashSet<_>>().len()
}
