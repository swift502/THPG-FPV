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
    gltf::GltfMaterialName,
    input::gamepad::{AxisSettings, ButtonAxisSettings, GamepadSettings},
    prelude::*,
    world_serialization::WorldInstanceReady,
};

use crate::world::{DATA_DIR, ShadowProxy, ZoneMesh};

pub fn plugin(app: &mut App) {
    app.add_plugins(PhysicsPlugins::default())
        .init_state::<CamMode>()
        .init_resource::<DroneCam>()
        .init_resource::<Rates>()
        .init_resource::<FlightModel>()
        .init_resource::<RcMap>()
        .init_resource::<DroneStatus>()
        .init_resource::<Launch>()
        .insert_resource(NoCollision::load())
        .add_systems(Startup, (spawn_drone, start_in_drone))
        .add_observer(raw_gamepad_settings)
        .add_observer(zone_loaded)
        .add_systems(OnEnter(CamMode::Drone), (enter_drone, reset_dlss))
        .add_systems(OnEnter(CamMode::Free), (enter_free, reset_dlss))
        .add_systems(
            Update,
            (
                toggle_mode.run_if(crate::menu::controls_active),
                world_colliders,
                (
                    adjust_cam.run_if(crate::menu::controls_active),
                    respawn.run_if(crate::menu::controls_active),
                    fly.run_if(in_state(crate::menu::MenuState::Closed)),
                    follow_camera,
                )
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

/// Radius of the collision sphere, metres.
const RADIUS: f32 = 0.05;

/// Betaflight rates ("Betaflight" rates type), the same on all three axes.
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct Rates {
    pub rc_rate: f32,
    pub super_rate: f32,
    pub rc_expo: f32,
}

impl Default for Rates {
    fn default() -> Self {
        Self {
            rc_rate: 1.1,
            super_rate: 0.8,
            rc_expo: 0.0,
        }
    }
}

/// Sea-level air density, kg/m³.
const AIR_DENSITY: f32 = 1.225;

/// The flight model's physical parameters; the pause menu's Physics tab edits them.
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct FlightModel {
    /// All-up weight, grams. Thrust scales with it, so it only changes how
    /// much air resistance slows the drone: heavier carries more momentum.
    pub mass: f32,
    /// Full-throttle thrust over weight (at 9.81 m/s²).
    pub thrust_weight: f32,
    /// Time constant of the motors reaching the throttle, ms. 0 is instant.
    pub motor_response: f32,
    /// Time constant of the body rates reaching the sticks' rates, ms. 0 is instant.
    pub rate_response: f32,
    /// Drag coefficient times frontal area, cm².
    pub drag_area: f32,
    /// Drag along the drone's up axis relative to sideways. Above 1 the drone
    /// grips the air in turns, like a real quad's flat profile.
    pub vertical_drag: f32,
    pub gravity: f32,
}

impl Default for FlightModel {
    fn default() -> Self {
        Self {
            mass: 400.0,
            // about 40 m/s² at full throttle
            thrust_weight: 6.0,
            motor_response: 0.0,
            rate_response: 0.0,
            // 0.03 /m of quadratic drag at 650 g
            drag_area: 318.0,
            vertical_drag: 1.0,
            gravity: 9.81,
        }
    }
}

impl FlightModel {
    /// Acceleration at full throttle, m/s².
    pub fn thrust(&self) -> f32 {
        self.thrust_weight * 9.81
    }

    /// Quadratic drag, 1/m: deceleration = drag · speed².
    pub fn drag(&self) -> f32 {
        0.5 * AIR_DENSITY * self.drag_area * 1e-4 / (self.mass * 1e-3)
    }

    /// Full-throttle speed where thrust balances drag (ignoring gravity), km/h.
    pub fn top_speed(&self) -> f32 {
        (self.thrust() / self.drag()).sqrt() * 3.6
    }
}

/// First-order lag: how far to move towards the target this frame.
fn response(time_constant_ms: f32, dt: f32) -> f32 {
    if time_constant_ms <= 0.0 {
        1.0
    } else {
        1.0 - (-dt * 1000.0 / time_constant_ms).exp()
    }
}

/// Betaflight's rate curve: stick deflection (-1..1) to rotation rate, deg/s.
pub fn betaflight_rate(stick: f32, rc_rate: f32, super_rate: f32, expo: f32) -> f32 {
    let abs = stick.abs();
    let stick = stick * (1.0 - expo) + stick * abs.powi(3) * expo;
    let rc_rate = if rc_rate > 2.0 {
        rc_rate + 14.54 * (rc_rate - 2.0)
    } else {
        rc_rate
    };
    let rate = 200.0 * rc_rate * stick;
    if super_rate > 0.0 {
        rate / (1.0 - abs * super_rate).clamp(0.01, 1.0)
    } else {
        rate
    }
}

/// FPV camera: uptilt and horizontal field of view, degrees. Arrow keys adjust.
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct DroneCam {
    pub tilt: f32,
    pub fov: f32,
}

impl Default for DroneCam {
    fn default() -> Self {
        Self {
            tilt: 65.0,
            fov: 120.0,
        }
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
    /// Motor output, 0..1.
    pub motor: f32,
}

#[derive(Component, Default)]
pub struct Drone {
    velocity: Vec3,
    /// Body rotation rates, rad/s.
    omega: Vec3,
    /// Motor output, 0..1.
    motor: f32,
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
/// channel as the transmitter sends it. An analog button reads 0 (a full -1)
/// until its first event, so it's `None` until it has read anything else
/// (`seen`); the sticks then rest centred instead of spinning the drone.
fn channel(gamepad: &Gamepad, index: usize, seen: &mut [bool; 8]) -> Option<f32> {
    use GamepadAxis as A;
    use GamepadButton as B;
    let axis = |a| Some(gamepad.get(a).unwrap_or(0.0));
    let mut button = |b| {
        let v = gamepad.get(b).unwrap_or(0.0);
        seen[index] |= v != 0.0;
        seen[index].then_some(v * 2.0 - 1.0)
    };
    match index {
        0 => axis(A::LeftStickX),
        1 => axis(A::LeftStickY).map(|v| -v),
        2 => axis(A::RightStickX),
        3 => button(B::LeftTrigger2),
        4 => button(B::RightTrigger2),
        5 => axis(A::RightStickY).map(|v| -v),
        6 => button(B::RightTrigger),
        7 => button(B::LeftTrigger),
        _ => Some(0.0),
    }
}

/// A transmitter's sticks are precise: no deadzones, and report every change.
fn raw_gamepad_settings(add: On<Add<Gamepad>>, mut commands: Commands, names: Query<&Name>) {
    if let Ok(name) = names.get(add.entity) {
        info!("gamepad connected: {name}");
    }
    commands.entity(add.entity).insert(GamepadSettings {
        default_axis_settings: AxisSettings::new(-1.0, 0.0, 0.0, 1.0, 0.0).unwrap(),
        default_button_axis_settings: ButtonAxisSettings {
            high: 1.0,
            low: 0.0,
            threshold: 0.0,
        },
        ..default()
    });
}

/// Materials the drone flies through (foliage, grass...): `data/no_collision.json`,
/// toggled in report mode (3).
#[derive(Resource, Default)]
pub struct NoCollision(pub std::collections::BTreeSet<String>);

fn no_collision_path() -> std::path::PathBuf {
    std::path::Path::new(DATA_DIR).join("no_collision.json")
}

impl NoCollision {
    fn load() -> Self {
        Self(
            std::fs::read_to_string(no_collision_path())
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
        )
    }

    /// Adds or removes `material`, saves the list, and returns whether it now collides.
    pub fn toggle(&mut self, material: &str) -> bool {
        let collides = !self.0.insert(material.to_owned());
        if collides {
            self.0.remove(material);
        }
        let list: Vec<String> = self.0.iter().map(|m| format!("  \"{m}\"")).collect();
        let json = if list.is_empty() {
            "[]\n".to_owned()
        } else {
            format!("[\n{}\n]\n", list.join(",\n"))
        };
        if let Err(e) = std::fs::write(no_collision_path(), json) {
            error!("saving no_collision.json: {e}");
        }
        collides
    }
}

/// On a full-detail zone root whose scene has loaded.
#[derive(Component)]
struct ZoneLoaded;

fn zone_loaded(
    ready: On<WorldInstanceReady>,
    mut commands: Commands,
    zones: Query<&ZoneMesh, With<WorldAssetRoot>>,
) {
    if zones.get(ready.entity).is_ok_and(|z| !z.lod) {
        commands.entity(ready.entity).insert(ZoneLoaded);
    }
}

/// Full-detail world scenes collide; LOD shells and the [`NoCollision`]
/// materials don't. Each zone becomes one static triangle mesh on its root: one
/// collider per mesh would be thousands of entities for physics to walk every
/// step. Rebuilt when the material list changes.
fn world_colliders(
    mut commands: Commands,
    no_collision: Res<NoCollision>,
    added: Query<Entity, Added<ZoneLoaded>>,
    loaded: Query<Entity, With<ZoneLoaded>>,
    children: Query<&Children>,
    nodes: Query<(
        &Transform,
        Option<&ChildOf>,
        Option<&Mesh3d>,
        Option<&GltfMaterialName>,
    )>,
    proxies: Query<(), With<ShadowProxy>>,
    meshes: Res<Assets<Mesh>>,
) {
    let roots: Vec<Entity> = if no_collision.is_changed() {
        loaded.iter().collect()
    } else {
        added.iter().collect()
    };
    for root in roots {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for entity in children.iter_descendants(root) {
            let Ok((_, _, Some(Mesh3d(mesh)), material)) = nodes.get(entity) else {
                continue;
            };
            if proxies.contains(entity) || material.is_some_and(|m| no_collision.0.contains(&m.0)) {
                continue;
            }
            let Some(mesh) = meshes.get(mesh) else {
                continue;
            };
            let (Some(positions), Some(mesh_indices)) = (
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    .and_then(|a| a.as_float3()),
                mesh.indices(),
            ) else {
                continue;
            };
            // transform into the zone root's space (the root sits at the origin)
            let mut affine = bevy::math::Affine3A::IDENTITY;
            let mut node = Some(entity);
            while let Some(e) = node
                && let Ok((transform, parent, ..)) = nodes.get(e)
            {
                affine = transform.compute_affine() * affine;
                node = parent.map(ChildOf::parent);
            }
            let base = vertices.len() as u32;
            vertices.extend(positions.iter().map(|&p| affine.transform_point3(p.into())));
            let mesh_indices: Vec<u32> = mesh_indices.iter().map(|i| base + i as u32).collect();
            indices.extend(mesh_indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]));
        }
        if indices.is_empty() {
            commands.entity(root).remove::<(RigidBody, Collider)>();
            continue;
        }
        match Collider::try_trimesh_with_config(
            vertices,
            indices,
            TrimeshFlags::MERGE_DUPLICATE_VERTICES,
        ) {
            Ok(collider) => {
                commands.entity(root).insert((RigidBody::Static, collider));
            }
            Err(e) => warn!("world collider: {e:?}"),
        }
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

/// Queued rather than the state's default, so entering runs once the camera and drone exist.
fn start_in_drone(mut next: ResMut<NextState<CamMode>>) {
    next.set(CamMode::Drone);
}

fn toggle_mode(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<State<CamMode>>,
    mut next: ResMut<NextState<CamMode>>,
) {
    if keys.just_pressed(KeyCode::Space) {
        next.set(match mode.get() {
            CamMode::Free => CamMode::Drone,
            CamMode::Drone => CamMode::Free,
        });
    }
}

/// Where the drone last took off; R respawns it there.
#[derive(Resource, Default)]
struct Launch(Transform);

/// The drone takes off from the camera, level, facing the same way.
fn enter_drone(
    camera: Single<(&Transform, &mut FreeCameraState), With<Camera3d>>,
    mut drone: Single<(&mut Transform, &mut Drone), Without<Camera3d>>,
    mut launch: ResMut<Launch>,
) {
    let (cam, mut free) = camera.into_inner();
    free.enabled = false;
    let (yaw, _, _) = cam.rotation.to_euler(EulerRot::YXZ);
    launch.0 =
        Transform::from_translation(cam.translation).with_rotation(Quat::from_rotation_y(yaw));
    *drone.0 = launch.0;
    *drone.1 = Drone::default();
}

/// R: back to the launch point, at rest.
fn respawn(
    keys: Res<ButtonInput<KeyCode>>,
    launch: Res<Launch>,
    mut drone: Single<(&mut Transform, &mut Drone)>,
) {
    if keys.just_pressed(KeyCode::KeyR) {
        *drone.0 = launch.0;
        *drone.1 = Drone::default();
    }
}

/// The free camera continues from the drone's view, levelled, at its default field of view.
fn enter_free(
    camera: Single<(&mut Transform, &mut FreeCameraState, &mut Projection), With<Camera3d>>,
) {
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
    rates: Res<Rates>,
    flight: Res<FlightModel>,
    time: Res<Time>,
    mut status: ResMut<DroneStatus>,
    mut seen: Local<[bool; 8]>,
    drone: Single<(Entity, &mut Transform, &mut Drone, &Collider)>,
    move_and_slide: MoveAndSlide,
) {
    let (entity, mut transform, mut drone, collider) = drone.into_inner();
    let dt = time.delta_secs();

    let gamepad = gamepads.iter().next();
    // until a channel reports (or with no transmitter): sticks centred, throttle off
    let rest = [0.0, 0.0, -1.0, 0.0];
    let mut k = 0;
    let [roll, pitch, throttle, yaw] = map.0.map(|(index, sign)| {
        k += 1;
        gamepad
            .and_then(|g| channel(g, index, &mut seen))
            .map_or(rest[k - 1], |v| (sign * v).clamp(-1.0, 1.0))
    });

    // ACRO: the sticks command body rates (roll right, pitch forward = nose down, yaw right)
    let rate =
        |stick| betaflight_rate(stick, rates.rc_rate, rates.super_rate, rates.rc_expo).to_radians();
    let target = -Vec3::new(rate(pitch), rate(yaw), rate(roll));
    drone.omega = drone.omega.lerp(target, response(flight.rate_response, dt));
    transform.rotation =
        (transform.rotation * Quat::from_scaled_axis(drone.omega * dt)).normalize();

    drone.motor += ((throttle + 1.0) * 0.5 - drone.motor) * response(flight.motor_response, dt);
    let up = transform.up().as_vec3();
    let v = drone.velocity;
    let v_up = up * v.dot(up);
    let drag = flight.drag() * v.length() * (v - v_up + flight.vertical_drag * v_up);
    let accel = up * drone.motor * flight.thrust() + Vec3::NEG_Y * flight.gravity - drag;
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

    *status = DroneStatus {
        connected: gamepad.is_some(),
        roll,
        pitch,
        throttle,
        yaw,
        speed: drone.velocity.length(),
        motor: drone.motor,
    };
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
