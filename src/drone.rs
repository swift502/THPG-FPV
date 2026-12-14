//! FPV drone in ACRO mode, flown with an RC transmitter in USB joystick mode
//! (Mode 2). Space switches between the free camera and the drone.
//!
//! The flight model is deliberately minimal: the sticks command body rotation
//! rates through Betaflight's rate curve (an ideal rate controller), the
//! throttle pushes along the body's up axis, and gravity and quadratic drag do
//! the rest. The drone is a small kinematic sphere moved with swept shape
//! casts ([`MoveAndSlide`]), so it can't pass through the world at any speed.

use avian3d::{math::*, prelude::*};
use bevy::{
    anti_alias::dlss::Dlss,
    camera_controller::free_camera::FreeCameraState,
    input::gamepad::{AxisSettings, ButtonAxisSettings, GamepadSettings},
    prelude::*,
};

use crate::world::ZoneMesh;

pub fn plugin(app: &mut App) {
    app.add_plugins(PhysicsPlugins::default())
        .init_state::<CamMode>()
        .init_resource::<DroneCam>()
        .init_resource::<RcMap>()
        .init_resource::<DroneStatus>()
        .add_systems(Startup, spawn_drone)
        .add_observer(raw_gamepad_settings)
        .add_observer(world_colliders)
        .add_systems(OnEnter(CamMode::Drone), (enter_drone, reset_dlss))
        .add_systems(OnEnter(CamMode::Free), (enter_free, reset_dlss))
        .add_systems(
            Update,
            (
                toggle_mode.run_if(crate::report::not_typing),
                (adjust_cam.run_if(crate::report::not_typing), fly, follow_camera)
                    .chain()
                    .run_if(in_state(CamMode::Drone)),
            ),
        );
}

/// Space toggles.
#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CamMode {
    #[default]
    Free,
    Drone,
}

/// Betaflight rates ("Betaflight" rates type), the same on all three axes.
const RC_RATE: f32 = 1.1;
const SUPER_RATE: f32 = 0.8;
const RC_EXPO: f32 = 0.0;

/// Radius of the collision sphere, metres.
const RADIUS: f32 = 0.15;
/// Acceleration at full throttle, m/s² (about 4:1 thrust to weight).
const MAX_THRUST: f32 = 40.0;
const GRAVITY: f32 = 9.81;
/// Quadratic drag, 1/m: deceleration = DRAG · speed². Sets the top speed.
const DRAG: f32 = 0.03;

/// Betaflight's rate curve: stick deflection (-1..1) to rotation rate, deg/s.
fn betaflight_rate(stick: f32, rc_rate: f32, super_rate: f32, expo: f32) -> f32 {
    let abs = stick.abs();
    let stick = stick * (1.0 - expo) + stick * abs.powi(3) * expo;
    let rc_rate = if rc_rate > 2.0 { rc_rate + 14.54 * (rc_rate - 2.0) } else { rc_rate };
    let rate = 200.0 * rc_rate * stick;
    if super_rate > 0.0 {
        rate / (1.0 - abs * super_rate).clamp(0.01, 1.0)
    } else {
        rate
    }
}

/// FPV camera: uptilt and horizontal field of view, degrees. Arrow keys adjust.
#[derive(Resource)]
pub struct DroneCam {
    pub tilt: f32,
    pub fov: f32,
}

impl Default for DroneCam {
    fn default() -> Self {
        Self { tilt: 60.0, fov: 120.0 }
    }
}

/// Stick positions, -1..1 (throttle low = -1), and live flight numbers for the HUD.
#[derive(Resource, Default)]
pub struct DroneStatus {
    pub connected: bool,
    pub roll: f32,
    pub pitch: f32,
    pub throttle: f32,
    pub yaw: f32,
    pub speed: f32,
}

#[derive(Component, Default)]
struct Drone {
    velocity: Vec3,
}

/// Which joystick channel drives roll, pitch, throttle and yaw.
/// `THPG_RC="0,1,2,3"` sets it (channel numbers from 0; a leading `-` inverts).
/// The default is AETR, EdgeTX's default channel order.
#[derive(Resource)]
struct RcMap([(usize, f32); 4]);

impl Default for RcMap {
    fn default() -> Self {
        let parsed: Option<Vec<(usize, f32)>> = std::env::var("THPG_RC").ok().map(|s| {
            s.split(',')
                .filter_map(|c| {
                    let c = c.trim();
                    let (sign, n) = c.strip_prefix('-').map_or((1.0, c), |n| (-1.0, n));
                    Some((n.parse().ok()?, sign))
                })
                .collect()
        });
        match parsed.as_deref() {
            Some(&[a, b, c, d]) => Self([a, b, c, d]),
            _ => Self([(0, 1.0), (1, 1.0), (2, 1.0), (3, 1.0)]),
        }
    }
}

/// How gilrs exposes a plain USB joystick's axes (no SDL mapping): by index,
/// with its default gamepad layout. Some become analog buttons (0..1), and on
/// Windows the two Y axes come in negated. This undoes both, giving each
/// channel as the transmitter sends it.
fn channel(gamepad: &Gamepad, index: usize) -> f32 {
    use GamepadAxis as A;
    use GamepadButton as B;
    let axis = |a| gamepad.get(a).unwrap_or(0.0);
    let button = |b| gamepad.get(b).map_or(0.0, |v| v * 2.0 - 1.0);
    match index {
        0 => axis(A::LeftStickX),
        1 => -axis(A::LeftStickY),
        2 => axis(A::RightStickX),
        3 => button(B::LeftTrigger2),
        4 => button(B::RightTrigger2),
        5 => -axis(A::RightStickY),
        6 => button(B::RightTrigger),
        7 => button(B::LeftTrigger),
        _ => 0.0,
    }
}

/// A transmitter's sticks are precise: no deadzones, and report every change.
fn raw_gamepad_settings(add: On<Add<Gamepad>>, mut commands: Commands, names: Query<&Name>) {
    if let Ok(name) = names.get(add.entity) {
        info!("gamepad connected: {name}");
    }
    commands.entity(add.entity).insert(GamepadSettings {
        default_axis_settings: AxisSettings::new(-1.0, 0.0, 0.0, 1.0, 0.0).unwrap(),
        default_button_axis_settings: ButtonAxisSettings { high: 1.0, low: 0.0, threshold: 0.0 },
        ..default()
    });
}

/// Full-detail world scenes collide (as triangle meshes); LOD shells don't.
fn world_colliders(add: On<Add<ZoneMesh>>, mut commands: Commands, zones: Query<&ZoneMesh, With<WorldAssetRoot>>) {
    if zones.get(add.entity).is_ok_and(|z| !z.lod) {
        commands.entity(add.entity).insert((
            RigidBody::Static,
            ColliderConstructorHierarchy::new(ColliderConstructor::TrimeshFromMesh),
        ));
    }
}

/// Switching modes is a camera cut: DLSS's past frames no longer apply.
fn reset_dlss(mut dlss: Query<&mut Dlss>) {
    for mut dlss in &mut dlss {
        dlss.reset = true;
    }
}

fn spawn_drone(mut commands: Commands) {
    commands.spawn((
        Drone::default(),
        RigidBody::Kinematic,
        // moved by `fly` with move and slide, not by the physics step
        CustomPositionIntegration,
        Collider::sphere(RADIUS),
        Transform::default(),
    ));
}

fn toggle_mode(keys: Res<ButtonInput<KeyCode>>, mode: Res<State<CamMode>>, mut next: ResMut<NextState<CamMode>>) {
    if keys.just_pressed(KeyCode::Space) {
        next.set(match mode.get() {
            CamMode::Free => CamMode::Drone,
            CamMode::Drone => CamMode::Free,
        });
    }
}

/// The drone takes off from the camera, level, facing the same way.
fn enter_drone(
    camera: Single<(&Transform, &mut FreeCameraState), With<Camera3d>>,
    mut drone: Single<(&mut Transform, &mut Drone), Without<Camera3d>>,
) {
    let (cam, mut free) = camera.into_inner();
    free.enabled = false;
    let (yaw, _, _) = cam.rotation.to_euler(EulerRot::YXZ);
    *drone.0 = Transform::from_translation(cam.translation).with_rotation(Quat::from_rotation_y(yaw));
    drone.1.velocity = Vec3::ZERO;
}

/// The free camera continues from the drone's view, levelled, at its default field of view.
fn enter_free(camera: Single<(&mut Transform, &mut FreeCameraState, &mut Projection), With<Camera3d>>) {
    let (mut transform, mut free, mut projection) = camera.into_inner();
    let (yaw, pitch, _) = transform.rotation.to_euler(EulerRot::YXZ);
    transform.rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
    free.yaw = yaw;
    free.pitch = pitch;
    free.velocity = Vec3::ZERO;
    free.enabled = true;
    if let Projection::Perspective(p) = &mut *projection {
        p.fov = PerspectiveProjection::default().fov;
    }
}

/// Arrow keys: left / right field of view, up / down camera tilt.
fn adjust_cam(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut cam: ResMut<DroneCam>) {
    let axis = |neg, pos| keys.pressed(pos) as i8 as f32 - keys.pressed(neg) as i8 as f32;
    let fov = axis(KeyCode::ArrowLeft, KeyCode::ArrowRight);
    let tilt = axis(KeyCode::ArrowDown, KeyCode::ArrowUp);
    if fov != 0.0 || tilt != 0.0 {
        let step = 30.0 * time.delta_secs();
        cam.fov = (cam.fov + fov * step).clamp(60.0, 170.0);
        cam.tilt = (cam.tilt + tilt * step).clamp(-30.0, 90.0);
    }
}

fn fly(
    gamepads: Query<&Gamepad>,
    map: Res<RcMap>,
    time: Res<Time>,
    mut status: ResMut<DroneStatus>,
    drone: Single<(Entity, &mut Transform, &mut Drone, &Collider)>,
    move_and_slide: MoveAndSlide,
) {
    let (entity, mut transform, mut drone, collider) = drone.into_inner();
    let dt = time.delta_secs();

    let gamepad = gamepads.iter().next();
    let [roll, pitch, throttle, yaw] =
        map.0.map(|(index, sign)| gamepad.map_or(0.0, |g| sign * channel(g, index)).clamp(-1.0, 1.0));
    // no transmitter: throttle off, so the drone drops instead of climbing at half throttle
    let throttle = if gamepad.is_some() { throttle } else { -1.0 };

    // ACRO: the sticks command body rates (roll right, pitch forward = nose down, yaw right)
    let rate = |stick| betaflight_rate(stick, RC_RATE, SUPER_RATE, RC_EXPO).to_radians();
    let omega = -Vec3::new(rate(pitch), rate(yaw), rate(roll));
    transform.rotation = (transform.rotation * Quat::from_scaled_axis(omega * dt)).normalize();

    let thrust = transform.up() * (throttle + 1.0) * 0.5 * MAX_THRUST;
    let v = drone.velocity;
    let accel = thrust + Vec3::NEG_Y * GRAVITY - DRAG * v.length() * v;
    let velocity = v + accel * dt;

    let out = move_and_slide.move_and_slide(
        collider,
        transform.translation.real(),
        Quat::IDENTITY,
        velocity,
        time.delta(),
        &MoveAndSlideConfig::default(),
        &SpatialQueryFilter::from_excluded_entities([entity]),
        |_| MoveAndSlideHitResponse::Accept,
    );
    transform.translation = out.position.f32();
    drone.velocity = out.projected_velocity;

    *status = DroneStatus { connected: gamepad.is_some(), roll, pitch, throttle, yaw, speed: drone.velocity.length() };
}

/// The FPV camera rides on the drone, tilted up. The field of view is
/// horizontal, as FPV cameras are specified; Bevy's is vertical.
fn follow_camera(
    cam: Res<DroneCam>,
    drone: Single<&Transform, With<Drone>>,
    camera: Single<(&mut Transform, &mut Projection), (With<Camera3d>, Without<Drone>)>,
) {
    let (mut transform, mut projection) = camera.into_inner();
    transform.translation = drone.translation;
    transform.rotation = drone.rotation * Quat::from_rotation_x(cam.tilt.to_radians());
    if let Projection::Perspective(p) = &mut *projection {
        p.fov = 2.0 * ((cam.fov.to_radians() * 0.5).tan() / p.aspect_ratio).atan();
    }
}
