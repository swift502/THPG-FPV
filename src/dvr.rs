//! Digital FPV video look (`dvr.wesl`) on the drone camera, after tonemapping and before the UI.

use bevy::{
    asset::embedded_asset,
    core_pipeline::{
        Core3dSystems,
        fullscreen_material::{FullscreenMaterial, FullscreenMaterialPlugin},
        tonemapping::tonemapping,
    },
    ecs::{schedule::ScheduleConfigs, system::BoxedSystem},
    prelude::*,
    render::{RenderApp, extract_component::ExtractComponent, render_resource::ShaderType},
    shader::ShaderRef,
};

use crate::drone::CamMode;

pub fn plugin(app: &mut App) {
    embedded_asset!(app, "dvr.wesl");
    app.add_plugins(FullscreenMaterialPlugin::<Dvr>::default())
        .init_resource::<DvrSettings>()
        .add_systems(Update, apply_dvr);
}

#[derive(Resource)]
pub struct DvrSettings {
    pub enabled: bool,
}

impl Default for DvrSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Component, ExtractComponent, Clone, Copy, Default, ShaderType)]
#[extract_app(RenderApp)]
pub struct Dvr {
    time: f32,
}

impl FullscreenMaterial for Dvr {
    fn fragment_shader() -> ShaderRef {
        "embedded://thpg_drone/dvr.wesl".into()
    }

    fn schedule_configs(system: ScheduleConfigs<BoxedSystem>) -> ScheduleConfigs<BoxedSystem> {
        system.in_set(Core3dSystems::PostProcess).after(tonemapping)
    }
}

/// On the camera while flying the drone with the effect enabled.
fn apply_dvr(
    mut commands: Commands,
    settings: Res<DvrSettings>,
    mode: Res<State<CamMode>>,
    time: Res<Time>,
    camera: Single<(Entity, Option<&mut Dvr>), With<Camera3d>>,
) {
    let (entity, dvr) = camera.into_inner();
    let on = settings.enabled && *mode.get() == CamMode::Drone;
    match (on, dvr) {
        (true, Some(mut dvr)) => dvr.time = time.elapsed_secs_wrapped(),
        (true, None) => {
            commands.entity(entity).insert(Dvr::default());
        }
        (false, Some(_)) => {
            commands.entity(entity).remove::<Dvr>();
        }
        (false, None) => {}
    }
}
