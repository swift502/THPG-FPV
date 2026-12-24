//! The FPV drone, flown by libfpv (`fpv`): real Betaflight on a simulated quad, with the
//! player's radio, gamepad or keyboard, set up in libfpv's overlay (F8). Space switches between
//! the free camera and the drone; R respawns it at its launch point.
//!
//! The world collides as static triangles: every full-detail zone's meshes, minus tunnel shells, the
//! [`NoCollision`] materials and, with the menu's Wire collision off, the [`Wires`], handed to libfpv
//! on a worker thread whenever they change (loading
//! takes about a second per million triangles). Each world segment has its own material, switched
//! off while [`crate::world::zones`] has the segment off. The drone launches from the ground under the
//! camera, and the camera rides on it with libfpv's FPV camera. Portal exits are centred after each pass.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Instant,
};

use bevy::{
    camera_controller::free_camera::FreeCameraState, gltf::GltfMaterialName, math::Affine3A,
    prelude::*, world_serialization::WorldInstanceReady,
};

use crate::{
    fpv::{self, Api, Fpv, FpvDrone, Frame},
    ui::menu::MenuState,
    world::portals::Portals,
    world::zones::{Segments, ZoneCollision},
    world::{ShadowProxy, TunnelShell, ZoneMesh, ZoneName},
};

pub fn plugin(app: &mut App) {
    app.init_state::<CamMode>()
        .init_resource::<Collision>()
        .init_resource::<Launch>()
        .init_resource::<Sim>()
        .insert_resource(NoCollision::load())
        .insert_resource(Wires::load())
        .init_resource::<DroneSettings>()
        .add_systems(Startup, start_in_drone)
        .add_systems(PostUpdate, set_portals)
        .add_observer(zone_loaded)
        .add_systems(OnEnter(CamMode::Drone), enter_drone)
        .add_systems(OnEnter(CamMode::Free), enter_free)
        .add_systems(
            Update,
            (
                toggle_mode.run_if(crate::ui::menu::controls_active),
                (gather_collision, load_collision, zone_materials).chain(),
                (
                    respawn.run_if(crate::ui::menu::controls_active),
                    launch,
                    hold,
                    tick,
                )
                    .chain()
                    .run_if(in_state(CamMode::Drone)),
                pause,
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

/// A world change waits this long for more before collision reloads, seconds.
const RELOAD_DELAY: f64 = 1.0;
/// How far below the camera the drone finds ground to launch from, metres.
const LAUNCH_DROP: f32 = 300.0;
/// After a respawn the drone is reset again every frame for this long, so it starts still.
const HOLD_SECS: f64 = 0.1;
/// After a launch the camera waits this long (simulation seconds) before following the drone:
/// the first frames can still show the old pose.
const SHOW_DELAY: f64 = 0.05;

/// Held around host-thread libfpv calls that touch the drone or the world, so loading collision
/// on its worker thread never overlaps them.
static SIM: Mutex<()> = Mutex::new(());

/// Install native two-way links on load and after edits. Retry if the collision worker is busy.
fn set_portals(fpv: Res<Fpv>, portals: Res<Portals>, mut pending: Local<bool>) {
    *pending |= portals.is_changed();
    if !*pending {
        return;
    }
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    let Ok(_lock) = SIM.try_lock() else { return };
    let links: Vec<_> = portals
        .native_links()
        .map(|link| {
            link.ends.each_ref().map(|end| fpv::Portal {
                position: end.position,
                rotation: end.pose().rotation.to_array(),
                half_width: link.size * 0.5,
                half_height: link.size * 0.5,
            })
        })
        .collect();
    // SAFETY: libfpv copies the links during the call.
    *pending = !fpv::check("setting portals", unsafe {
        (api.portals_set)(links.as_ptr(), links.len() as u32)
    });
}

// --- collision

/// Materials the drone flies through (foliage, grass...): `no_collision.json` (default in `data/`, see `paths`),
/// toggled in tagging mode (1, `inspect::tagging`).
#[derive(Resource, Default)]
pub struct NoCollision(pub BTreeSet<String>);

impl NoCollision {
    const FILE: &str = "no_collision.json";

    fn load() -> Self {
        Self(load_materials(
            Self::FILE,
            include_str!("../../data/no_collision.json"),
        ))
    }

    /// Adds or removes `material`, saves the list, and returns whether it is now listed.
    #[cfg(feature = "dev")]
    pub fn toggle(&mut self, material: &str) -> bool {
        toggle_material(&mut self.0, Self::FILE, material)
    }
}

/// Wire materials (cables, power lines): `wires.json`, toggled in tagging mode (2). They collide only with
/// [`DroneSettings::wire_collision`] on.
#[derive(Resource, Default)]
pub struct Wires(pub BTreeSet<String>);

impl Wires {
    const FILE: &str = "wires.json";

    fn load() -> Self {
        Self(load_materials(
            Self::FILE,
            include_str!("../../data/wires.json"),
        ))
    }

    /// Adds or removes `material`, saves the list, and returns whether it is now listed.
    #[cfg(feature = "dev")]
    pub fn toggle(&mut self, material: &str) -> bool {
        toggle_material(&mut self.0, Self::FILE, material)
    }
}

/// The menu's drone settings.
#[derive(Resource, Default)]
pub struct DroneSettings {
    /// [`Wires`] collide (off by default).
    pub wire_collision: bool,
}

/// A data file's list of material keys.
fn load_materials(file: &str, default: &str) -> BTreeSet<String> {
    serde_json::from_str(&crate::paths::read_data(file, default)).unwrap_or_default()
}

/// Adds or removes `material` and saves the list; returns whether it is now listed.
#[cfg(feature = "dev")]
fn toggle_material(list: &mut BTreeSet<String>, file: &str, material: &str) -> bool {
    let listed = !list.remove(material);
    if listed {
        list.insert(material.to_owned());
    }
    let lines: Vec<String> = list.iter().map(|m| format!("  \"{m}\"")).collect();
    let json = if lines.is_empty() {
        "[]\n".to_owned()
    } else {
        format!("[\n{}\n]\n", lines.join(",\n"))
    };
    if let Err(e) = crate::paths::write_data(file, &json) {
        error!("saving {file}: {e}");
    }
    listed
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
    loaded: bool,
}

/// A zone scene's node: its transform, parent, and mesh and material if it has them.
type SceneNode = (
    &'static Transform,
    Option<&'static ChildOf>,
    Option<&'static Mesh3d>,
    Option<&'static GltfMaterialName>,
);

/// Full-detail zones collide; LOD shells, the [`NoCollision`] materials and, with wire collision off, the
/// [`Wires`] don't. Each zone becomes one triangle list, rebuilt when the material lists or the setting change.
#[allow(clippy::too_many_arguments)]
fn gather_collision(
    time: Res<Time<Real>>,
    mut collision: ResMut<Collision>,
    no_collision: Res<NoCollision>,
    wires: Res<Wires>,
    settings: Res<DroneSettings>,
    added: Query<Entity, Added<ZoneLoaded>>,
    loaded: Query<Entity, With<ZoneLoaded>>,
    names: Query<&ZoneName>,
    segments: Res<Segments>,
    children: Query<&Children>,
    nodes: Query<SceneNode, Without<TunnelShell>>,
    proxies: Query<(), With<ShadowProxy>>,
    meshes: Res<Assets<Mesh>>,
) {
    let roots: Vec<Entity> =
        if no_collision.is_changed() || wires.is_changed() || settings.is_changed() {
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
            let skipped = material.is_some_and(|m| {
                no_collision.0.contains(&m.0)
                    || (!settings.wire_collision && wires.0.contains(&m.0))
            });
            if proxies.contains(entity) || skipped {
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
            let mut affine = Affine3A::IDENTITY;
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
        let segment = names.get(root).ok().and_then(|n| segments.of(&n.0));
        collision.zones.insert(
            root,
            ZoneTriangles {
                positions: Arc::new(positions),
                indices: Arc::new(indices),
                material: segment.map_or(0, segment_material),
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

/// A world segment's collision material.
fn segment_material(segment: usize) -> u8 {
    segment as u8 + 1
}

/// Segments that are off stop colliding.
fn zone_materials(fpv: Res<Fpv>, zones: Res<ZoneCollision>, mut applied: Local<Option<Vec<bool>>>) {
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    for (segment, &collides) in zones.0.iter().enumerate() {
        if applied.as_ref().and_then(|a| a.get(segment)) == Some(&collides) {
            continue;
        }
        let material = fpv::Material {
            restitution: 0.2,
            friction: 0.55,
            flags: if collides {
                0
            } else {
                fpv::MATERIAL_NO_COLLISION
            },
        };
        fpv::check("zone material", unsafe {
            (api.material_set)(segment_material(segment), &material)
        });
    }
    *applied = Some(zones.0.clone());
}

/// The highest ground at most [`LAUNCH_DROP`] below `origin`.
fn ground_below(collision: &Collision, zones: &ZoneCollision, origin: Vec3) -> Option<Vec3> {
    let p = origin.xz();
    let mut best: Option<f32> = None;
    for zone in collision.zones.values() {
        if zone.material > 0 && !zones.0.get(zone.material as usize - 1).is_none_or(|c| *c) {
            continue;
        }
        let vertex = |i: u32| {
            let i = i as usize * 3;
            Vec3::from_slice(&zone.positions[i..i + 3])
        };
        for &[a, b, c] in zone.indices.as_chunks().0 {
            let [a, b, c] = [vertex(a), vertex(b), vertex(c)];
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

// --- camera modes

/// Queued rather than the state's default, so entering runs once the camera exists. Report mode
/// (`THPG_REPORT=1`, dev builds) and a given start view (`THPG_CAM`, e.g. reproducing a report) start in free camera
/// instead.
fn start_in_drone(mut next: ResMut<NextState<CamMode>>) {
    #[cfg(feature = "dev")]
    if crate::inspect::starts_in_report() {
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

fn enter_drone(mut free: Single<&mut FreeCameraState, With<Camera3d>>, mut launch: ResMut<Launch>) {
    free.enabled = false;
    launch.pending = true;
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

// --- the drone

/// Position and rotation.
type Pose = (Vec3, Quat);

/// libfpv's drone. Only touched on the main thread, under [`SIM`].
struct DronePtr(*mut FpvDrone);
// SAFETY: libfpv's drone functions are called from one thread at a time (the main thread)
unsafe impl Send for DronePtr {}
unsafe impl Sync for DronePtr {}

// SAFETY (all): the drone is libfpv's; the pointers are to locals that outlive the calls
impl DronePtr {
    fn create(api: &Api, (position, rotation): Pose) -> Option<Self> {
        let mut drone = std::ptr::null_mut();
        let created = unsafe {
            let mut desc: fpv::DroneDesc = std::mem::zeroed();
            (api.drone_desc_defaults)(&mut desc);
            desc.position = position.to_array();
            desc.rotation = rotation.to_array();
            desc.pilot_position = position.to_array();
            fpv::check("creating the drone", (api.drone_create)(&desc, &mut drone))
        };
        created.then_some(Self(drone))
    }

    /// A fresh battery and props.
    fn repair(&self, api: &Api) {
        fpv::check("repair", unsafe { (api.drone_repair)(self.0) });
    }

    /// At `pose`, still.
    fn reset(&self, api: &Api, (position, rotation): Pose) {
        let (p, r) = (position.to_array(), rotation.to_array());
        fpv::check("reset", unsafe {
            (api.drone_reset)(self.0, p.as_ptr(), r.as_ptr())
        });
    }

    fn set_pilot(&self, api: &Api, position: Vec3) {
        let p = position.to_array();
        fpv::check("pilot", unsafe {
            (api.drone_set_pilot_position)(self.0, p.as_ptr())
        });
    }
}

#[derive(Resource)]
pub struct Sim {
    drone: Option<DronePtr>,
    frame: Box<Frame>,
    /// The simulation time from which the camera follows the drone again, after a launch.
    show_from: Option<f64>,
    /// Reset takes the bottom of the frame. Measure the centre offset at launch for this quad.
    centre_height: f32,
    /// The camera shows `frame`.
    shown: bool,
}

impl Default for Sim {
    fn default() -> Self {
        Self {
            drone: None,
            frame: Frame::new(),
            show_from: None,
            centre_height: 0.0,
            shown: false,
        }
    }
}

impl Sim {
    /// The frame the camera shows, for the video feed and the OSD.
    pub fn view(&self) -> Option<&Frame> {
        self.shown.then_some(&*self.frame)
    }
}

/// Where the drone last took off; R respawns it there.
#[derive(Resource, Default)]
struct Launch {
    pose: Option<Pose>,
    /// Launch from the camera as soon as the world collides.
    pending: bool,
    /// Real time until which a respawned drone is pinned at its launch pose.
    hold_until: f64,
}

/// Puts the drone on the ground under the camera, facing the same way, with a fresh battery and
/// props. Creates it the first time.
fn launch(
    fpv: Res<Fpv>,
    collision: Res<Collision>,
    zones: Res<ZoneCollision>,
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
    let position =
        ground_below(&collision, &zones, camera.translation).unwrap_or(camera.translation);
    let pose = (position, Quat::from_rotation_y(yaw));
    launch.pose = Some(pose);
    sim.show_from = None;
    sim.shown = false;
    match &sim.drone {
        Some(drone) => {
            drone.repair(api);
            drone.reset(api, pose);
            drone.set_pilot(api, position);
        }
        None => sim.drone = DronePtr::create(api, pose),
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
    let (Some(api), Some(drone), Some(pose)) = (fpv::api(), &sim.drone, launch.pose) else {
        return;
    };
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    drone.repair(api);
    drone.reset(api, pose);
    launch.hold_until = time.elapsed_secs_f64() + HOLD_SECS;
}

/// Pins a respawned drone at its launch pose with zero velocity for [`HOLD_SECS`].
fn hold(time: Res<Time<Real>>, launch: Res<Launch>, sim: Res<Sim>) {
    if time.elapsed_secs_f64() >= launch.hold_until {
        return;
    }
    let (Some(api), Some(drone), Some(pose)) = (fpv::api(), &sim.drone, launch.pose) else {
        return;
    };
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    drone.reset(api, pose);
}

/// Native passes have already turned on the physics thread. For other passes
/// rotate the quad, its velocity and the attached camera together.
fn centre_exit(
    api: &Api,
    drone: &DronePtr,
    frame: &mut Frame,
    exit: Transform,
    turn: Quat,
    height: f32,
) {
    let rotation = turn * Quat::from_array(frame.rotation);
    // One centimetre clear of the plane so rounding cannot trigger a return.
    let centre = exit.translation + exit.forward() * 0.01;
    let base = centre - rotation * Vec3::Y * height;
    // SAFETY: the caller holds SIM, and all arrays live through the calls.
    if !fpv::check("centering drone", unsafe {
        (api.drone_reset)(
            drone.0,
            base.to_array().as_ptr(),
            rotation.to_array().as_ptr(),
        )
    }) {
        return;
    }
    frame.rotation = rotation.to_array();
    frame.velocity = (turn * Vec3::from_array(frame.velocity)).to_array();
    fpv::check("restoring exit velocity", unsafe {
        (api.drone_push)(drone.0, frame.velocity.as_ptr(), 1)
    });
    // Present the centred pose on this frame too.
    let offset = Vec3::from_array(frame.camera.position) - Vec3::from_array(frame.position);
    frame.position = centre.to_array();
    frame.camera.position = (centre + turn * offset).to_array();
    frame.camera.rotation = (turn * Quat::from_array(frame.camera.rotation)).to_array();
}

/// Advances the drone and puts the camera on it.
fn tick(
    pacer: Res<crate::render::latency::Clock>,
    portals: Res<Portals>,
    launch: Res<Launch>,
    time: Res<Time<Real>>,
    mut sim: ResMut<Sim>,
    camera: Single<(&mut Transform, &mut Projection), With<Camera3d>>,
) {
    let Some(api) = fpv::api() else { return };
    let sim = &mut *sim;
    let Some(drone) = &sim.drone else { return };
    pacer.wait_for_pose();
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    let frame = &mut *sim.frame;
    let passes = frame.portal_passes;
    let previous = Vec3::from_array(frame.position);
    let replay = frame.flags & fpv::DRONE_REPLAY != 0;
    if !fpv::check("tick", unsafe {
        (api.drone_tick)(drone.0, time.delta_secs(), frame)
    }) {
        return;
    }
    if frame.flags & fpv::DRONE_REPLAY == 0 {
        if !sim.shown {
            if let Some((spawn, _)) = launch.pose {
                let height = frame.position[1] - spawn.y;
                if (0.0..0.5).contains(&height) {
                    sim.centre_height = height;
                }
            }
        } else if !replay && time.elapsed_secs_f64() >= launch.hold_until {
            // Never sweep the jump made by a native pass or a respawn.
            let crossing = if frame.portal_passes != passes {
                portals
                    .exit(frame.last_portal)
                    .map(|end| (end.pose(), Quat::IDENTITY))
            } else {
                portals.drone_crossing(previous, frame.position.into())
            };
            if let Some((exit, turn)) = crossing {
                centre_exit(api, drone, frame, exit, turn, sim.centre_height);
            }
        }
    }
    let show_from = *sim.show_from.get_or_insert(frame.sim_time + SHOW_DELAY);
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
    mut applied: Local<Option<bool>>,
) {
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    let paused = *mode.get() != CamMode::Drone || *menu.get() != MenuState::Closed;
    if *applied != Some(paused) {
        *applied = Some(paused);
        unsafe { (api.set_paused)(paused as i32) };
    }
}
