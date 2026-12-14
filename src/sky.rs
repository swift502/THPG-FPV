//! Atmosphere sky and a movable sun with cascaded shadows.

use std::f32::consts::FRAC_PI_2;

use bevy::{
    light::{
        atmosphere::ScatteringMedium, light_consts::lux, Atmosphere, CascadeShadowConfigBuilder, GlobalAmbientLight,
        SunDisk,
    },
    prelude::*,
};

pub fn plugin(app: &mut App) {
    app.insert_resource(GlobalAmbientLight::NONE)
        .insert_resource(SunAngles::from_env())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                move_sun.run_if(crate::menu::controls_active).run_if(in_state(crate::drone::CamMode::Free)),
                apply_sun.run_if(resource_changed::<SunAngles>),
            )
                .chain(),
        );
}

/// The sun's direction, radians. THPG_SUN="azimuth,elevation" sets the start (default 0.6,0.6); reports record it.
#[derive(Resource, Clone, Copy)]
pub struct SunAngles {
    pub azimuth: f32,
    pub elevation: f32,
}

impl SunAngles {
    fn from_env() -> Self {
        let v: Vec<f32> = std::env::var("THPG_SUN")
            .ok()
            .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
            .unwrap_or_default();
        match v[..] {
            [azimuth, elevation] => Self { azimuth, elevation },
            _ => Self { azimuth: 0.6, elevation: 0.6 },
        }
    }
}

#[derive(Component)]
struct Sun;

fn setup(mut commands: Commands, mut media: ResMut<Assets<ScatteringMedium>>, angles: Res<SunAngles>) {
    commands.spawn(Atmosphere::earth(media.add(ScatteringMedium::earth(256, 256))));
    commands.spawn((
        Sun,
        DirectionalLight {
            illuminance: lux::RAW_SUNLIGHT,
            shadow_maps_enabled: true,
            ..default()
        },
        SunDisk::EARTH,
        CascadeShadowConfigBuilder {
            num_cascades: 4,
            first_cascade_far_bound: 20.0,
            maximum_distance: 450.0,
            ..default()
        }
        .build(),
        sun_transform(&angles),
    ));
}

fn sun_transform(a: &SunAngles) -> Transform {
    let to_sun = Vec3::new(
        a.elevation.cos() * a.azimuth.cos(),
        a.elevation.sin(),
        a.elevation.cos() * a.azimuth.sin(),
    );
    Transform::default().looking_to(-to_sun, Vec3::Y)
}

/// Arrow keys (free camera): left / right turn the sun, up / down raise and lower it.
fn move_sun(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut angles: ResMut<SunAngles>) {
    let axis = |neg, pos| keys.pressed(pos) as i8 as f32 - keys.pressed(neg) as i8 as f32;
    let azimuth = axis(KeyCode::ArrowLeft, KeyCode::ArrowRight);
    let elevation = axis(KeyCode::ArrowDown, KeyCode::ArrowUp);
    if azimuth != 0.0 || elevation != 0.0 {
        let step = time.delta_secs();
        angles.azimuth += azimuth * step;
        angles.elevation = (angles.elevation + elevation * step * 0.5).clamp(-0.2, FRAC_PI_2 - 0.01);
    }
}

fn apply_sun(angles: Res<SunAngles>, mut sun: Single<&mut Transform, With<Sun>>) {
    **sun = sun_transform(&angles);
}
