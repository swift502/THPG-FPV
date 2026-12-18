//! The FPV drone, flown by libfpv (`fpv.rs`): real Betaflight on a simulated quad, with the
//! player's radio, gamepad or keyboard, set up in libfpv's overlay (F8). Space switches between
//! the free camera and the drone; R respawns it at its launch point.
//!
//! The world collides as static triangles: every full-detail zone's meshes, minus the
//! [`NoCollision`] materials, handed to libfpv on a worker thread whenever they change (loading
//! takes about a second per million triangles). The zones hidden in the bridge tunnel get their
//! own material, switched off while they're hidden. The drone launches from the ground under the
//! camera, and the camera rides on it with libfpv's FPV camera.

use std::{
    collections::HashMap,
    ffi::CStr,
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Instant,
};

use bevy::{
    camera_controller::free_camera::FreeCameraState, gltf::GltfMaterialName, prelude::*,
    world_serialization::WorldInstanceReady,
};

use crate::{
    fpv::{self, Fpv, FpvDrone, Frame, InputStatus},
    menu::MenuState,
    tunnel::HIDDEN_ZONES,
    world::{ShadowProxy, ZoneMesh, ZoneName},
};

pub fn plugin(app: &mut App) {
    app.init_state::<CamMode>()
        .init_resource::<DroneStatus>()
        .init_resource::<Collision>()
        .init_resource::<Launch>()
        .insert_resource(Sim {
            drone: None,
            frame: Frame::new(),
            show_from: None,
            shown: false,
            paused: None,
        })
        .insert_resource(NoCollision::load())
        .add_systems(Startup, start_in_drone)
        .add_observer(zone_loaded)
        .add_systems(OnEnter(CamMode::Drone), enter_drone)
        .add_systems(OnEnter(CamMode::Free), enter_free)
        .add_systems(
            Update,
            (
                toggle_mode.run_if(crate::menu::controls_active),
                (gather_collision, load_collision, tunnel_material).chain(),
                (
                    respawn.run_if(crate::menu::controls_active),
                    launch,
                    hold,
                    tick,
                )
                    .chain()
                    .run_if(in_state(CamMode::Drone)),
                pause,
                input_status,
            )
                .chain(),
        );
}

/// Space toggles.
#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CamMode {
    #[default]
    Free,
    Drone,
}

/// Collision material of the zones hidden in the bridge tunnel (`tunnel.rs`).
const TUNNEL_MATERIAL: u8 = 1;
/// A world change waits this long for more before collision reloads, seconds.
const RELOAD_DELAY: f64 = 1.0;
/// How far below the camera the drone finds ground to launch from, metres.
const LAUNCH_DROP: f32 = 300.0;

/// Held around host-thread libfpv calls that touch the drone or the world, so loading collision
/// on its worker thread never overlaps them.
static SIM: Mutex<()> = Mutex::new(());

/// For the HUD.
#[derive(Resource, Default)]
pub struct DroneStatus {
    /// Why there is no drone yet: libfpv missing, or collision still loading.
    pub waiting: Option<String>,
    pub armed: bool,
    pub crashed: bool,
    pub failsafe: bool,
    pub speed_kmh: f32,
    /// Betaflight's arming disable flags, as text.
    pub arming_disabled: String,
    /// 0 none, 1 radio, 2 gamepad, 3 keyboard.
    pub input_source: i32,
    pub input_device: String,
    pub input_needs_setup: bool,
}

/// Materials the drone flies through (foliage, grass...): `no_collision.json` (default in `data/`, see `paths`),
/// toggled in report mode (3).
#[derive(Resource, Default)]
pub struct NoCollision(pub std::collections::BTreeSet<String>);

impl NoCollision {
    fn load() -> Self {
        Self(
            serde_json::from_str(&crate::paths::read_data(
                "no_collision.json",
                include_str!("../data/no_collision.json"),
            ))
            .unwrap_or_default(),
        )
    }

    /// Adds or removes `material`, saves the list, and returns whether it now collides.
    #[cfg(feature = "dev")]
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
        if let Err(e) = crate::paths::write_data("no_collision.json", &json) {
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

/// One zone's collision triangles, world space.
struct ZoneTriangles {
    positions: Arc<Vec<f32>>,
    indices: Arc<Vec<u32>>,
    material: u8,
}

/// The world's collision triangles and their loading into libfpv.
#[derive(Resource, Default)]
pub struct Collision {
    zones: HashMap<Entity, ZoneTriangles>,
    /// When the triangles last changed without libfpv having them yet.
    changed: Option<f64>,
    job: Option<JoinHandle<()>>,
    /// libfpv has had the world at least once.
    pub loaded: bool,
    /// Set by `tunnel.rs`: the tunnel's hidden zones don't collide.
    pub tunnel_hidden: bool,
}

/// Full-detail zones collide; LOD shells and the [`NoCollision`] materials don't. Each zone
/// becomes one triangle list, rebuilt when the material list changes.
#[allow(clippy::too_many_arguments)]
fn gather_collision(
    time: Res<Time<Real>>,
    mut collision: ResMut<Collision>,
    no_collision: Res<NoCollision>,
    added: Query<Entity, Added<ZoneLoaded>>,
    loaded: Query<Entity, With<ZoneLoaded>>,
    names: Query<&ZoneName>,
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
    if roots.is_empty() {
        return;
    }
    for root in roots {
        let mut positions = Vec::new();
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
            let (Some(mesh_positions), Some(mesh_indices)) = (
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
            let base = (positions.len() / 3) as u32;
            positions.extend(
                mesh_positions
                    .iter()
                    .flat_map(|&p| affine.transform_point3(p.into()).to_array()),
            );
            indices.extend(mesh_indices.iter().map(|i| base + i as u32));
        }
        indices.truncate(indices.len() / 3 * 3);
        if indices.is_empty() {
            collision.zones.remove(&root);
            continue;
        }
        let hidden = names
            .get(root)
            .is_ok_and(|n| HIDDEN_ZONES.contains(&n.0.as_str()));
        collision.zones.insert(
            root,
            ZoneTriangles {
                positions: Arc::new(positions),
                indices: Arc::new(indices),
                material: if hidden { TUNNEL_MATERIAL } else { 0 },
            },
        );
    }
    collision.changed = Some(time.elapsed_secs_f64());
}

/// Hands the world to libfpv once it has stopped changing for [`RELOAD_DELAY`].
fn load_collision(fpv: Res<Fpv>, time: Res<Time<Real>>, mut collision: ResMut<Collision>) {
    if collision.job.as_ref().is_some_and(JoinHandle::is_finished) {
        let _ = collision.job.take().unwrap().join();
        collision.loaded = true;
    }
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    let Some(changed) = collision.changed else {
        return;
    };
    if collision.job.is_some() || time.elapsed_secs_f64() - changed < RELOAD_DELAY {
        return;
    }
    collision.changed = None;
    let zones: Vec<_> = collision
        .zones
        .values()
        .map(|z| (z.positions.clone(), z.indices.clone(), z.material))
        .collect();
    collision.job = Some(std::thread::spawn(move || {
        let meshes: Vec<fpv::FpvMesh> = zones
            .iter()
            .map(|(positions, indices, material)| fpv::FpvMesh {
                positions: positions.as_ptr(),
                vertex_count: (positions.len() / 3) as u32,
                vertex_stride: 0,
                indices: indices.as_ptr(),
                triangle_count: (indices.len() / 3) as u32,
                materials: std::ptr::null(),
                material: *material,
            })
            .collect();
        let triangles: usize = zones.iter().map(|z| z.1.len() / 3).sum();
        let _sim = SIM.lock().unwrap_or_else(|e| e.into_inner());
        let start = Instant::now();
        // SAFETY: the meshes point into `zones`, alive until the call returns (libfpv copies them)
        let result = unsafe { (api.static_surfaces_load)(meshes.as_ptr(), meshes.len() as u32) };
        if fpv::check("loading collision", result) {
            info!(
                "libfpv collision: {triangles} triangles in {} zones, {:.1} s",
                zones.len(),
                start.elapsed().as_secs_f32()
            );
        }
    }));
}

/// The tunnel's hidden zones stop colliding while they're hidden.
fn tunnel_material(fpv: Res<Fpv>, collision: Res<Collision>, mut applied: Local<Option<bool>>) {
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    if *applied == Some(collision.tunnel_hidden) {
        return;
    }
    *applied = Some(collision.tunnel_hidden);
    let material = fpv::Material {
        restitution: 0.2,
        friction: 0.55,
        flags: if collision.tunnel_hidden {
            fpv::MATERIAL_NO_COLLISION
        } else {
            0
        },
    };
    unsafe {
        fpv::check(
            "tunnel material",
            (api.material_set)(TUNNEL_MATERIAL, &material),
        )
    };
}

/// The highest ground at most [`LAUNCH_DROP`] below `origin`.
fn ground_below(collision: &Collision, origin: Vec3) -> Option<Vec3> {
    let p = origin.xz();
    let mut best: Option<f32> = None;
    for zone in collision.zones.values() {
        if collision.tunnel_hidden && zone.material == TUNNEL_MATERIAL {
            continue;
        }
        let vertex = |i: u32| {
            let i = i as usize * 3;
            Vec3::from_slice(&zone.positions[i..i + 3])
        };
        for t in zone.indices.chunks_exact(3) {
            let [a, b, c] = [vertex(t[0]), vertex(t[1]), vertex(t[2])];
            let (a2, b2, c2) = (a.xz(), b.xz(), c.xz());
            if p.cmplt(a2.min(b2).min(c2)).any() || p.cmpgt(a2.max(b2).max(c2)).any() {
                continue;
            }
            // barycentric coordinates in the horizontal plane
            let area = (b2 - a2).perp_dot(c2 - a2);
            if area.abs() < 1e-9 {
                continue;
            }
            let u = (b2 - p).perp_dot(c2 - p) / area;
            let v = (c2 - p).perp_dot(a2 - p) / area;
            let w = 1.0 - u - v;
            if u < 0.0 || v < 0.0 || w < 0.0 {
                continue;
            }
            let y = a.y * u + b.y * v + c.y * w;
            if y <= origin.y && y >= origin.y - LAUNCH_DROP && best.is_none_or(|b| y > b) {
                best = Some(y);
            }
        }
    }
    best.map(|y| Vec3::new(origin.x, y, origin.z))
}

/// Queued rather than the state's default, so entering runs once the camera exists. Report mode
/// (`THPG_REPORT=1`, dev builds) and a given start view (`THPG_CAM`, e.g. reproducing a report) start in free camera
/// instead.
fn start_in_drone(mut next: ResMut<NextState<CamMode>>) {
    #[cfg(feature = "dev")]
    if crate::report::starts_active() {
        return;
    }
    if std::env::var_os("THPG_CAM").is_none() {
        next.set(CamMode::Drone);
    }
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

/// libfpv's drone. Only touched on the main thread, under [`SIM`].
struct DronePtr(*mut FpvDrone);
// SAFETY: libfpv's drone functions are called from one thread at a time (the main thread)
unsafe impl Send for DronePtr {}
unsafe impl Sync for DronePtr {}

#[derive(Resource)]
pub struct Sim {
    drone: Option<DronePtr>,
    frame: Box<Frame>,
    /// The simulation time from which the camera follows the drone again, after a launch.
    show_from: Option<f64>,
    /// The camera shows `frame`.
    shown: bool,
    paused: Option<bool>,
}

impl Sim {
    /// The frame the camera shows, for the video feed and the OSD.
    pub fn view(&self) -> Option<&Frame> {
        self.shown.then_some(&*self.frame)
    }
}

/// Where the drone last took off (position, rotation); R respawns it there.
#[derive(Resource, Default)]
struct Launch {
    pose: Option<(Vec3, Quat)>,
    /// Launch from the camera as soon as the world collides.
    pending: bool,
    /// Real time until which a respawned drone is pinned at its launch pose.
    hold_until: f64,
}

/// After a respawn the drone is reset again every frame for this long, so it starts still.
const HOLD_SECS: f64 = 0.1;

fn enter_drone(mut free: Single<&mut FreeCameraState, With<Camera3d>>, mut launch: ResMut<Launch>) {
    free.enabled = false;
    launch.pending = true;
}

/// Puts the drone on the ground under the camera, facing the same way, with a fresh battery and
/// props. Creates it the first time.
fn launch(
    fpv: Res<Fpv>,
    collision: Res<Collision>,
    mut launch: ResMut<Launch>,
    mut sim: ResMut<Sim>,
    camera: Single<&Transform, With<Camera3d>>,
) {
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    if !launch.pending || !collision.loaded {
        return;
    }
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    launch.pending = false;
    let (yaw, _, _) = camera.rotation.to_euler(EulerRot::YXZ);
    let position = ground_below(&collision, camera.translation).unwrap_or(camera.translation);
    let rotation = Quat::from_rotation_y(yaw);
    launch.pose = Some((position, rotation));
    let (p, r) = (position.to_array(), rotation.to_array());
    sim.show_from = None;
    sim.shown = false;
    // SAFETY: the pointers are to locals that outlive the calls
    unsafe {
        if let Some(drone) = &sim.drone {
            fpv::check("repair", (api.drone_repair)(drone.0));
            fpv::check("reset", (api.drone_reset)(drone.0, p.as_ptr(), r.as_ptr()));
            fpv::check("pilot", (api.drone_set_pilot_position)(drone.0, p.as_ptr()));
            return;
        }
        let mut desc: fpv::DroneDesc = std::mem::zeroed();
        (api.drone_desc_defaults)(&mut desc);
        desc.position = p;
        desc.rotation = r;
        desc.pilot_position = p;
        let mut drone = std::ptr::null_mut();
        if fpv::check("creating the drone", (api.drone_create)(&desc, &mut drone)) {
            sim.drone = Some(DronePtr(drone));
        }
    }
}

/// R: back to the launch point, repaired.
fn respawn(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time<Real>>,
    mut launch: ResMut<Launch>,
    sim: Res<Sim>,
) {
    if !keys.just_pressed(KeyCode::KeyR) {
        return;
    }
    let (Some(api), Some(drone), Some((position, rotation))) =
        (fpv::api(), &sim.drone, launch.pose)
    else {
        return;
    };
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    let (p, r) = (position.to_array(), rotation.to_array());
    unsafe {
        fpv::check("repair", (api.drone_repair)(drone.0));
        fpv::check("reset", (api.drone_reset)(drone.0, p.as_ptr(), r.as_ptr()));
    }
    launch.hold_until = time.elapsed_secs_f64() + HOLD_SECS;
}

/// Pins a respawned drone at its launch pose with zero velocity for [`HOLD_SECS`].
fn hold(time: Res<Time<Real>>, launch: Res<Launch>, sim: Res<Sim>) {
    if time.elapsed_secs_f64() >= launch.hold_until {
        return;
    }
    let (Some(api), Some(drone), Some((position, rotation))) =
        (fpv::api(), &sim.drone, launch.pose)
    else {
        return;
    };
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    let (p, r) = (position.to_array(), rotation.to_array());
    // SAFETY: the pointers are to locals that outlive the call
    unsafe {
        fpv::check("reset", (api.drone_reset)(drone.0, p.as_ptr(), r.as_ptr()));
    }
}

/// Advances the drone and puts the camera on it.
fn tick(
    time: Res<Time<Real>>,
    mut sim: ResMut<Sim>,
    mut status: ResMut<DroneStatus>,
    camera: Single<(&mut Transform, &mut Projection), With<Camera3d>>,
) {
    let Some(api) = fpv::api() else { return };
    let Some(drone) = sim.drone.as_ref().map(|d| d.0) else {
        return;
    };
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    let sim = &mut *sim;
    let frame = &mut *sim.frame;
    if !fpv::check("tick", unsafe {
        (api.drone_tick)(drone, time.delta_secs(), frame)
    }) {
        return;
    }
    status.armed = frame.flags & fpv::DRONE_ARMED != 0;
    status.crashed = frame.flags & fpv::DRONE_CRASHED != 0;
    status.failsafe = frame.flags & fpv::DRONE_FAILSAFE != 0;
    status.speed_kmh = frame.speed_kmh;
    status.arming_disabled = unsafe { CStr::from_ptr(frame.arming_disable_text.as_ptr()) }
        .to_string_lossy()
        .into_owned();

    // the first frames after a launch can still show the old pose
    let show_from = *sim.show_from.get_or_insert(frame.sim_time + 0.05);
    if frame.sim_time < show_from {
        return;
    }
    sim.shown = true;
    let (mut transform, mut projection) = camera.into_inner();
    let cam = &frame.camera;
    transform.translation = Vec3::from_array(cam.position);
    transform.rotation = Quat::from_array(cam.rotation).normalize();
    if let Projection::Perspective(p) = &mut *projection {
        p.fov = cam.fov_y_degrees.to_radians();
        p.near = cam.near_plane.max(0.001);
    }
}

/// Betaflight runs only while the drone is flown.
fn pause(
    fpv: Res<Fpv>,
    mode: Res<State<CamMode>>,
    menu: Res<State<MenuState>>,
    mut sim: ResMut<Sim>,
) {
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    let paused = *mode.get() != CamMode::Drone || *menu.get() != MenuState::Closed;
    if sim.paused != Some(paused) {
        sim.paused = Some(paused);
        unsafe { (api.set_paused)(paused as i32) };
    }
}

fn input_status(
    fpv: Res<Fpv>,
    collision: Res<Collision>,
    sim: Res<Sim>,
    mut status: ResMut<DroneStatus>,
) {
    status.waiting = if !fpv.ready {
        Some(fpv.error.clone().unwrap_or_default())
    } else if !collision.loaded {
        Some("loading collision".into())
    } else if sim.drone.is_none() {
        Some("starting".into())
    } else {
        None
    };
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    let mut input: InputStatus = unsafe { std::mem::zeroed() };
    input.struct_size = size_of::<InputStatus>() as u32;
    if unsafe { (api.input_get_status)(&mut input) } == 0 {
        status.input_source = input.source;
        status.input_device = unsafe { CStr::from_ptr(input.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        status.input_needs_setup = input.needs_setup != 0;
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
        let default = PerspectiveProjection::default();
        p.fov = default.fov;
        p.near = default.near;
    }
}
