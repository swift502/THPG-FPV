//! Atmosphere sky and a movable sun with cascaded shadows.

use bevy::{
    camera::visibility::RenderLayers,
    light::{
        Atmosphere, AtmosphereEnvironmentMapLight, CascadeShadowConfigBuilder,
        GeneratedEnvironmentMapLight, GlobalAmbientLight, SunDisk, atmosphere::ScatteringMedium,
        light_consts::lux,
    },
    prelude::*,
};

pub fn plugin(app: &mut App) {
    app.add_plugins(super::shadows::plugin)
        .insert_resource(GlobalAmbientLight::NONE)
        .insert_resource(SunAngles::from_env())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                apply_sun.run_if(resource_changed::<SunAngles>),
                apply_cascades.run_if(resource_changed::<crate::render::camera::DisplaySettings>),
                freeze_env_map,
            ),
        );
}

/// The sun's direction, radians. THPG_SUN="azimuth,elevation" sets the start (default 0.6,0.6); reports record it.
#[derive(Resource, Clone, Copy)]
pub struct SunAngles {
    pub azimuth: f32,
    pub elevation: f32,
}

impl SunAngles {
    pub const DEFAULT: Self = Self {
        azimuth: 0.6,
        elevation: 0.6,
    };

    /// Unit vector towards the sun.
    pub fn to_sun(self) -> Vec3 {
        Vec3::new(
            self.elevation.cos() * self.azimuth.cos(),
            self.elevation.sin(),
            self.elevation.cos() * self.azimuth.sin(),
        )
    }

    fn from_env() -> Self {
        let v: Vec<f32> = std::env::var("THPG_SUN")
            .ok()
            .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
            .unwrap_or_default();
        match v[..] {
            [azimuth, elevation] => Self { azimuth, elevation },
            _ => Self::DEFAULT,
        }
    }
}

#[derive(Component)]
struct Sun;

fn setup(
    mut commands: Commands,
    mut media: ResMut<Assets<ScatteringMedium>>,
    angles: Res<SunAngles>,
) {
    commands.spawn(Atmosphere::earth(
        media.add(ScatteringMedium::earth(256, 256)),
    ));
    commands.spawn((
        Sun,
        DirectionalLight {
            illuminance: lux::RAW_SUNLIGHT,
            shadow_maps_enabled: true,
            ..default()
        },
        SunDisk::EARTH,
        RenderLayers::from_layers(&[0, crate::world::SHADOW_LAYER]),
        sun_transform(*angles),
    ));
}

/// More cascades keep shadows sharp further out, but each one draws the scene again. None turns shadows off.
fn apply_cascades(
    settings: Res<crate::render::camera::DisplaySettings>,
    sun: Single<(Entity, &mut DirectionalLight), With<Sun>>,
    mut commands: Commands,
) {
    let (entity, mut light) = sun.into_inner();
    let enabled = settings.shadow_cascades > 0;
    if light.shadow_maps_enabled != enabled {
        light.shadow_maps_enabled = enabled;
    }
    if !enabled {
        return;
    }
    commands.entity(entity).insert(
        CascadeShadowConfigBuilder {
            num_cascades: settings.shadow_cascades.clamp(1, 4) as usize,
            first_cascade_far_bound: 20.0,
            maximum_distance: 450.0,
            ..default()
        }
        .build(),
    );
}

fn sun_transform(angles: SunAngles) -> Transform {
    Transform::default().looking_to(-angles.to_sun(), Vec3::Y)
}

fn apply_sun(angles: Res<SunAngles>, mut sun: Single<&mut Transform, With<Sun>>) {
    **sun = sun_transform(*angles);
}

/// Bevy re-filters the atmosphere's environment cubemap every frame, which costs the render thread about a
/// millisecond. The sky only changes with the sun, so once the sun has been still for a while the filtering is
/// switched off, leaving the last filtered maps in `EnvironmentMapLight`; moving the sun switches it back on. The
/// startup delay leaves time for the filter's pipelines to compile.
fn freeze_env_map(
    angles: Res<SunAngles>,
    time: Res<Time>,
    mut still_since: Local<f32>,
    mut frozen: Local<Option<GeneratedEnvironmentMapLight>>,
    camera: Single<
        (Entity, Option<&GeneratedEnvironmentMapLight>),
        With<AtmosphereEnvironmentMapLight>,
    >,
    mut commands: Commands,
) {
    const STARTUP: f32 = 10.0;
    const STILL: f32 = 1.0;
    let now = time.elapsed_secs();
    let (entity, generator) = *camera;
    if angles.is_changed() && !angles.is_added() {
        *still_since = now;
        if let Some(generator) = frozen.take() {
            commands.entity(entity).insert(generator);
        }
    } else if let Some(generator) = generator
        && now > STARTUP
        && now - *still_since > STILL
    {
        *frozen = Some(generator.clone());
        commands
            .entity(entity)
            .remove::<GeneratedEnvironmentMapLight>();
    }
}
