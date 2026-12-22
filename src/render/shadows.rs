//! Reuse the sun's depth maps while they still cover their camera slices. Keep Bevy's texel
//! grid and cascade splits, including the overlap. Only the depth range needs extra room.

use bevy::{
    light::{CascadeShadowConfig, Cascades, SimulationLightSystems, cascade::Cascade},
    pbr::{Shadow, SkipGpuPreprocess, ViewLightEntities, ViewShadowBindings},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_phase::ViewBinnedRenderPhases,
        render_resource::{PipelineCache, TextureId},
        view::ExtractedView,
    },
};

use crate::world::ZoneName;

pub fn plugin(app: &mut App) {
    app.init_resource::<ShadowState>()
        .add_plugins(ExtractResourcePlugin::<ShadowState>::default())
        .add_systems(
            PostUpdate,
            stabilize
                .after(SimulationLightSystems::UpdateDirectionalLightCascades)
                .before(SimulationLightSystems::UpdateLightFrusta),
        );
    app.sub_app_mut(RenderApp)
        .init_resource::<CachedPhases>()
        .add_systems(
            Render,
            (
                reuse
                    .after(RenderSystems::Queue)
                    .before(RenderSystems::PhaseSort),
                restore.in_set(RenderSystems::Cleanup),
            ),
        );
}

#[derive(Resource, Clone, Default, ExtractResource)]
#[extract_app(RenderApp)]
struct ShadowState {
    invalidate: bool,
    time: f32,
    moving: Vec<Vec3>,
}

fn stabilize(
    camera: Single<(Entity, &Projection, &GlobalTransform), With<Camera3d>>,
    sun: Single<(
        &DirectionalLight,
        &CascadeShadowConfig,
        &mut Cascades,
        Ref<GlobalTransform>,
    )>,
    changed: Query<(), (With<ZoneName>, Changed<Visibility>)>,
    time: Res<Time<Real>>,
    moving: Query<(&GlobalTransform, &InheritedVisibility), With<crate::world::Spin>>,
    mut state: ResMut<ShadowState>,
    mut previous: Local<Vec<Cascade>>,
) {
    let (entity, projection, transform) = *camera;
    let (light, config, mut cascades, sun_transform) = sun.into_inner();
    state.time = time.elapsed_secs();
    state.moving.clear();
    state.moving.extend(
        moving
            .iter()
            .filter(|(_, shown)| shown.get())
            .map(|(t, _)| t.translation()),
    );
    state.invalidate =
        !changed.is_empty() || sun_transform.is_changed() || !light.shadow_maps_enabled;
    if state.invalidate {
        previous.clear();
    }
    // The overlay camera doesn't render the world.
    cascades.cascades.retain(|&view, _| view == entity);
    let Some(slices) = cascades.cascades.get_mut(&entity) else {
        return;
    };
    let mut near = config.minimum_distance;
    for (i, (slice, &far)) in slices.iter_mut().zip(&config.bounds).enumerate() {
        let corners = projection.get_frustum_corners(-near, -far);
        near = far * (1.0 - config.overlap_proportion);
        if let Some(old) = previous.get(i)
            && old.texel_size == slice.texel_size
        {
            let clip_from_camera = old.clip_from_world * transform.to_matrix();
            if corners.iter().all(|&p| {
                let q = clip_from_camera.transform_point3a(p);
                q.x.abs().max(q.y.abs()) < 0.99 && (0.01..0.99).contains(&q.z)
            }) {
                *slice = old.clone();
                continue;
            }
        }
        // Reverse Z. Without headroom on both ends even a tiny movement clips a corner.
        let pad = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 1.0, 0.8),
            Quat::IDENTITY,
            Vec3::Z * 0.1,
        );
        slice.clip_from_cascade = pad * slice.clip_from_cascade;
        slice.clip_from_world = pad * slice.clip_from_world;
    }
    previous.clone_from(slices);
}

/// Keep Bevy's persistent mesh bins up to date through queue and sweep. Set clean
/// views aside before sorting, batching and uploading their indirect draw data.
#[derive(Resource, Default)]
struct CachedPhases(ViewBinnedRenderPhases<Shadow>);

fn restore(mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>, mut cached: ResMut<CachedPhases>) {
    phases.extend(cached.0.drain());
}

fn reuse(
    mut commands: Commands,
    camera: Single<(&ViewShadowBindings, &mut ViewLightEntities), With<Camera3d>>,
    views: Query<(&ExtractedView, Has<SkipGpuPreprocess>)>,
    pipelines: Res<PipelineCache>,
    mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>,
    mut cached: ResMut<CachedPhases>,
    state: Res<ShadowState>,
    mut cache: Local<Vec<Option<(TextureId, Mat4, f32)>>>,
) {
    let (bindings, mut lights) = camera.into_inner();
    let redraw =
        state.invalidate || state.time < 8.0 || pipelines.waiting_pipelines().next().is_some();
    let id = bindings.directional_light_depth_texture.id();
    let mut index = 0;
    cache.resize(lights.lights.len(), None);
    lights.lights.retain(|&entity| {
        let i = index;
        index += 1;
        let Ok((view, skipped)) = views.get(entity) else {
            cache[i] = None;
            return true;
        };
        let mut reuse = false;
        if let Some(matrix) = view.clip_from_world {
            // The Harbor globe is the only moving caster (radius 2.82 m, rim speed 0.15 m/s).
            // Allow less than a quarter texel of motion. Also refresh for late-loading assets.
            let scale = view.clip_from_view.x_axis.x;
            let moving = state.moving.iter().any(|&p| {
                matrix.transform_point3(p).truncate().abs().max_element() <= 1.0 + 3.0 * scale
            });
            let texel = 2.0 / (scale * view.viewport.z as f32);
            let interval = if moving {
                (0.25 * texel / 0.15).min(0.5)
            } else {
                1.0
            };
            reuse = !redraw
                && cache[i].is_some_and(|(texture, old, since)| {
                    texture == id && old == matrix && state.time - since < interval
                });
            if !reuse {
                cache[i] = Some((id, matrix, state.time));
            }
        } else {
            cache[i] = None;
        }
        if reuse && let Some(phase) = phases.remove(&view.retained_view_entity) {
            cached.0.insert(view.retained_view_entity, phase);
        }
        if reuse && !skipped {
            commands.entity(entity).insert(SkipGpuPreprocess);
        } else if !reuse && skipped {
            commands.entity(entity).remove::<SkipGpuPreprocess>();
        }
        !reuse
    });
}
