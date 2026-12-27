//! Cache sun shadows while each map covers its camera slice. The two outer
//! maps cover turns in any direction. Keep Bevy's original near detail.

use bevy::{
    light::{
        CascadeShadowConfig, Cascades, DirectionalLightShadowMap, SimulationLightSystems,
        cascade::Cascade,
    },
    pbr::{Shadow, SkipGpuPreprocess, ViewLightEntities, ViewShadowBindings},
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_phase::ViewBinnedRenderPhases,
        render_resource::{PipelineCache, TextureId},
        view::{ExtractedView, RenderShadowMapVisibleEntities},
    },
};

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
}

fn stabilize(
    camera: Single<(Entity, &Projection, &GlobalTransform), With<Camera3d>>,
    sun: Single<(
        &DirectionalLight,
        &CascadeShadowConfig,
        &mut Cascades,
        Ref<GlobalTransform>,
    )>,
    time: Res<Time<Real>>,
    map: Res<DirectionalLightShadowMap>,
    mut state: ResMut<ShadowState>,
    mut previous: Local<Vec<Cascade>>,
) {
    let (entity, projection, transform) = *camera;
    let (light, config, mut cascades, sun_transform) = sun.into_inner();
    state.time = time.elapsed_secs();
    state.invalidate = sun_transform.is_changed() || !light.shadow_maps_enabled;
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
        let distant = i > 0 && i + 2 >= config.bounds.len();
        if distant {
            // A sphere around the eye contains this slice at every camera rotation.
            // Extra room lets the drone travel before another redraw is needed.
            let radius = corners.iter().map(|p| p.length()).fold(0., f32::max);
            anchor(slice, transform.translation(), radius, map.size);
        }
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
        if distant {
            continue;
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

/// Centre a distant map in the sun's coordinate system, snapped to whole texels.
/// The light looks down -Z. Reverse Z maps the near plane to 1 and the far to 0.
fn anchor(slice: &mut Cascade, eye: Vec3, radius: f32, resolution: usize) {
    let width = (2.1 * radius).ceil();
    let depth = 2.7 * radius;
    let texel = width / resolution as f32;
    let mut rotation = slice.world_from_cascade;
    rotation.w_axis = Vec4::W;
    let mut view = rotation.transpose();
    let centre = (view.transform_point3(eye) / texel).round() * texel;
    let origin = centre + Vec3::Z * (depth * 0.5);
    view.w_axis = (-origin).extend(1.);
    slice.world_from_cascade.w_axis = rotation * origin.extend(1.);
    slice.clip_from_cascade = Mat4::from_scale_rotation_translation(
        Vec3::new(2. / width, 2. / width, 1. / depth),
        Quat::IDENTITY,
        Vec3::Z,
    );
    slice.clip_from_world = slice.clip_from_cascade * view;
    slice.texel_size = texel;
}

/// Keep Bevy's persistent mesh bins up to date through queue and sweep. Set clean
/// views aside before sorting, batching and uploading their indirect draw data.
#[derive(Resource, Default)]
struct CachedPhases(ViewBinnedRenderPhases<Shadow>);

fn restore(mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>, mut cached: ResMut<CachedPhases>) {
    phases.extend(cached.0.drain());
}

#[allow(clippy::too_many_arguments)]
fn reuse(
    mut commands: Commands,
    camera: Single<(&ViewShadowBindings, &mut ViewLightEntities), With<Camera3d>>,
    views: Query<(&ExtractedView, Has<SkipGpuPreprocess>)>,
    casters: Query<&RenderShadowMapVisibleEntities>,
    pipelines: Res<PipelineCache>,
    mut phases: ResMut<ViewBinnedRenderPhases<Shadow>>,
    mut cached: ResMut<CachedPhases>,
    state: Res<ShadowState>,
    mut cache: Local<Vec<Option<(TextureId, Mat4)>>>,
) {
    let (bindings, mut lights) = camera.into_inner();
    // Refresh once after the last pipeline is ready, too. An incomplete
    // shadow pass may have skipped casters while their shaders compiled.
    let loading = pipelines.waiting_pipelines().next().is_some();
    let redraw = state.invalidate || state.time < 4.0 || loading;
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
            // Only refresh cascades whose caster lists changed at a zone boundary.
            let unchanged = casters
                .iter()
                .find_map(|light| light.subviews.get(&view.retained_view_entity))
                .and_then(|(_, list)| list.get::<Mesh3d>())
                .is_some_and(|meshes| {
                    meshes.added_entities.is_empty() && meshes.removed_entities.is_empty()
                });
            reuse = unchanged && !redraw && cache[i] == Some((id, matrix));
            if loading {
                cache[i] = None;
            } else if !reuse {
                cache[i] = Some((id, matrix));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchored_map_covers_turns_and_stays_on_the_texel_grid() {
        let mut slice = Cascade {
            world_from_cascade: Mat4::from_rotation_y(0.63),
            clip_from_cascade: Mat4::IDENTITY,
            clip_from_world: Mat4::IDENTITY,
            texel_size: 0.,
        };
        let eye = Vec3::new(-315., 20., 160.);
        anchor(&mut slice, eye, 500., 2048);
        for dir in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::ONE.normalize()] {
            for sign in [-1., 1.] {
                let p = eye + dir * (500. * sign);
                let clip = slice.clip_from_world.transform_point3(p);
                assert!(clip.truncate().abs().max_element() < 0.99);
                assert!((0.01..0.99).contains(&clip.z));
                assert!(
                    clip.distance(
                        (slice.clip_from_cascade * slice.world_from_cascade.inverse())
                            .transform_point3(p)
                    ) < 1e-5
                );
            }
        }
        let centre = slice
            .world_from_cascade
            .inverse()
            .transform_point3(Vec3::ZERO)
            / slice.texel_size;
        assert!(centre.truncate().distance(centre.truncate().round()) < 0.001);
    }
}
