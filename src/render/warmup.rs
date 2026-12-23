//! Keep map meshes ready across zone changes. Prepare their main, depth and
//! shadow pipelines a few at a time, without adding them to any draw list.

use std::any::TypeId;

use bevy::{
    camera::visibility::{SetViewVisibility, VisibilitySystems},
    pbr::{RenderMeshInstances, collect_gpu_culled_meshes, set_mesh_motion_vector_flags},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        camera::DirtySpecializations,
        sync_world::MainEntity,
        view::{RenderShadowMapVisibleEntities, RenderVisibleEntities, RenderVisibleEntitiesClass},
    },
};

use crate::world::ZoneMesh;

pub fn plugin(app: &mut App) {
    app.add_systems(
        PostUpdate,
        keep_extracted.in_set(VisibilitySystems::CheckVisibility),
    );
    app.sub_app_mut(RenderApp)
        .init_resource::<Warmup>()
        .add_systems(
            Render,
            (
                // Prepass specialization runs in PrepareMeshes, before the other two.
                begin
                    .in_set(RenderSystems::PrepareMeshes)
                    .after(collect_gpu_culled_meshes)
                    .before(set_mesh_motion_vector_flags),
                finish
                    .after(RenderSystems::Specialize)
                    .before(RenderSystems::Queue),
            ),
        );
}

/// ViewVisibility controls extraction. InheritedVisibility and frustum checks
/// still determine the per-camera and per-light lists, including hidden zones.
fn keep_extracted(mut meshes: Query<&mut ViewVisibility, (With<ZoneMesh>, With<Mesh3d>)>) {
    for mut mesh in &mut meshes {
        mesh.set_visible();
    }
}

#[derive(Resource, Default)]
struct Warmup {
    count: usize,
    stable: u32,
    todo: Vec<MainEntity>,
    active: bool,
}

// Wait for the scene to settle, then spread the map over about 180 frames.
const SETTLE: u32 = 12;
const BATCH: usize = 80;

#[derive(bevy::ecs::system::SystemParam)]
struct Views<'w, 's> {
    cameras: Query<'w, 's, &'static mut RenderVisibleEntities, With<Camera3d>>,
    lights: Query<'w, 's, &'static mut RenderShadowMapVisibleEntities>,
}

impl Views<'_, '_> {
    fn each(&mut self, mut visit: impl FnMut(&mut RenderVisibleEntitiesClass)) {
        let mut meshes = |view: &mut RenderVisibleEntities| {
            if let Some(class) = view.classes.get_mut(&TypeId::of::<Mesh3d>()) {
                visit(class);
            }
        };
        for mut camera in &mut self.cameras {
            meshes(&mut camera);
        }
        for mut light in &mut self.lights {
            for (_, view) in light.subviews.values_mut() {
                meshes(view);
            }
        }
    }
}

fn begin(mut warm: ResMut<Warmup>, instances: Res<RenderMeshInstances>, mut views: Views) {
    let RenderMeshInstances::GpuBuilding(meshes) = &*instances else {
        return;
    };
    if meshes.len() != warm.count {
        warm.count = meshes.len();
        warm.stable = 0;
    }
    if warm.stable < SETTLE {
        warm.stable += 1;
        if warm.stable < SETTLE {
            return;
        }
        warm.todo = meshes.keys().copied().collect();
    }
    if warm.todo.is_empty() {
        return;
    }
    warm.active = true;
    let left = warm.todo.len().saturating_sub(BATCH);
    views.each(|class| {
        // Bevy specializes the additions. Leave the actual visible set alone.
        for &id in &warm.todo[left..] {
            if !class.entity_pair_is_visible(Entity::PLACEHOLDER, id) {
                class.added_entities.push((Entity::PLACEHOLDER, id));
            }
        }
        class.sort_added_entities();
    });
    warm.todo.truncate(left);
}

fn finish(mut warm: ResMut<Warmup>, dirty: Res<DirtySpecializations>, mut views: Views) {
    // A view change (e.g. GI becoming ready) clears Bevy's pipeline selections.
    if !dirty.views.is_empty() {
        warm.stable = 0;
    }
    if !warm.active {
        return;
    }
    warm.active = false;
    views.each(restore);
}

/// Only genuine additions belong in the render queue.
fn restore(class: &mut RenderVisibleEntitiesClass) {
    let mut list = std::mem::take(&mut class.added_entities);
    list.retain(|&(e, id)| class.entity_pair_is_visible(e, id));
    class.added_entities = list;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_real_additions_reach_the_draw_queue() {
        let mut world = World::new();
        let visible = (
            Entity::PLACEHOLDER,
            MainEntity::from(world.spawn_empty().id()),
        );
        let hidden = (
            Entity::PLACEHOLDER,
            MainEntity::from(world.spawn_empty().id()),
        );
        let mut meshes = RenderVisibleEntitiesClass::default();
        meshes.update_cpu_culled_entities(&[visible]);
        meshes.added_entities.push(hidden);
        meshes.sort_added_entities();
        restore(&mut meshes);
        assert_eq!(meshes.added_entities, [visible]);
        assert_eq!(meshes.entities_cpu_culling, [visible]);
    }
}
