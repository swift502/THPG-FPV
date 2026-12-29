//! The FPV drone, flown by libfpv (`fpv`): real Betaflight on a simulated quad, with the
//! player's radio, gamepad or keyboard, set up in libfpv's overlay (F8). The app starts in spawn selection
//! (`ui::spawn`), and M returns to it. Space switches between the free camera and the drone; R respawns it at its
//! launch point.
//!
//! The drone launches from the chosen spawn point, or else from the ground under the camera, once the world collides
//! (`collision`), and the camera rides on it with libfpv's FPV camera. After each tick, `pass_portal` moves a drone
//! that crossed a portal ([`crate::world::portals`]) to the exit.

use bevy::{camera_controller::free_camera::FreeCameraState, prelude::*};

use crate::{
    fpv::{
        self, Api, Fpv, FpvDrone, Frame,
        collision::{self, Collision, SIM},
    },
    render::camera::reset_lens,
    ui::menu::MenuState,
    world::{
        portals::{Crossing, Portals},
        zones::ZoneCollision,
    },
};

pub fn plugin(app: &mut App) {
    app.init_state::<CamMode>()
        .init_resource::<Launch>()
        .init_resource::<Sim>()
        .add_systems(Startup, start_mode)
        .add_systems(OnEnter(CamMode::Drone), enter_drone)
        .add_systems(OnEnter(CamMode::Free), enter_free)
        .add_systems(OnEnter(CamMode::Spawn), forget_spawn)
        .add_systems(
            Update,
            (
                toggle_mode.run_if(crate::ui::menu::controls_active),
                collision::update(),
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

/// Space toggles between the free camera and the drone. M goes to spawn selection from either; only spawning leaves
/// it.
#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum CamMode {
    #[default]
    Free,
    Drone,
    /// Choosing where the drone spawns (`ui::spawn`).
    Spawn,
}

/// After a respawn the drone is reset again every frame for this long, so it starts still.
const HOLD_SECS: f64 = 0.1;
/// After a launch the camera waits this long (simulation seconds) before following the drone:
/// the first frames can still show the old pose.
const SHOW_DELAY: f64 = 0.05;

// --- camera modes

/// Spawn selection. Queued rather than the state's default, so entering runs once the camera exists. Report mode
/// (`THPG_REPORT=1`, dev builds) and a given start view (`THPG_CAM`, e.g. reproducing a report) start in free camera
/// instead.
fn start_mode(mut next: ResMut<NextState<CamMode>>) {
    if crate::inspect::starts_in_report() {
        return;
    }
    if !crate::env::is_set("THPG_CAM") {
        next.set(CamMode::Spawn);
    }
}

fn toggle_mode(
    keys: Res<ButtonInput<KeyCode>>,
    mode: Res<State<CamMode>>,
    mut next: ResMut<NextState<CamMode>>,
    mut launch: ResMut<Launch>,
) {
    // R in the drone is `respawn`'s; from the free camera it goes back to the drone as well
    if keys.just_pressed(KeyCode::KeyR) && *mode.get() == CamMode::Free {
        if launch.again() {
            next.set(CamMode::Drone);
        }
    } else if keys.just_pressed(KeyCode::KeyM) && *mode.get() != CamMode::Spawn {
        next.set(CamMode::Spawn);
    } else if keys.just_pressed(KeyCode::Space) {
        next.set(match mode.get() {
            CamMode::Free => CamMode::Drone,
            CamMode::Drone => CamMode::Free,
            CamMode::Spawn => return,
        });
    }
}

fn enter_drone(mut free: Single<&mut FreeCameraState, With<Camera3d>>, mut launch: ResMut<Launch>) {
    free.enabled = false;
    launch.pending = true;
}

/// A spawn chosen but not yet launched from is dropped on leaving the drone.
fn forget_spawn(mut launch: ResMut<Launch>) {
    launch.chosen = None;
}

/// The free camera continues from the drone's view, levelled, at its default field of view.
fn enter_free(
    camera: Single<(&mut Transform, &mut FreeCameraState, &mut Projection), With<Camera3d>>,
    mut launch: ResMut<Launch>,
) {
    launch.chosen = None;
    let (mut transform, mut free, mut projection) = camera.into_inner();
    let (yaw, pitch, _) = transform.rotation.to_euler(EulerRot::YXZ);
    transform.rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
    free.yaw = yaw;
    free.pitch = pitch;
    free.velocity = Vec3::ZERO;
    free.enabled = true;
    reset_lens(&mut projection);
}

// --- the drone

/// Metres; about twice a 5 inch quad's.
const MAX_CENTRE_HEIGHT: f32 = 0.1;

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
    /// The quad's centre above its bottom, which resets place it by. Measured at launch, up to
    /// [`MAX_CENTRE_HEIGHT`].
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
            centre_height: MAX_CENTRE_HEIGHT,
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
pub struct Launch {
    pose: Option<Pose>,
    /// Launch as soon as the world collides.
    pending: bool,
    /// Where the next launch is, instead of under the camera.
    chosen: Option<Pose>,
    /// Real time until which a respawned drone is pinned at its launch pose.
    hold_until: f64,
}

impl Launch {
    /// The next launch is from `position`, facing `yaw` (radians).
    pub fn at(&mut self, position: Vec3, yaw: f32) {
        self.chosen = Some((position, Quat::from_rotation_y(yaw)));
    }

    /// The next launch is from where the drone last took off, if it has: the pause menu's Respawn. Whether it has.
    pub fn again(&mut self) -> bool {
        self.chosen = self.pose;
        self.pending |= self.pose.is_some();
        self.pose.is_some()
    }
}

/// Puts the drone at the chosen spawn, else on the ground under the camera, facing the same way, with a fresh battery
/// and props. Creates it the first time.
fn launch(
    fpv: Res<Fpv>,
    collision: Res<Collision>,
    zones: Res<ZoneCollision>,
    mut launch: ResMut<Launch>,
    mut sim: ResMut<Sim>,
    camera: Single<&Transform, With<Camera3d>>,
) {
    let Some(api) = fpv.api() else {
        return;
    };
    if !launch.pending || !collision.loaded() {
        return;
    }
    let Ok(_lock) = SIM.try_lock() else {
        return;
    };
    launch.pending = false;
    let pose = launch.chosen.take().unwrap_or_else(|| {
        let (yaw, _, _) = camera.rotation.to_euler(EulerRot::YXZ);
        let position = collision
            .ground_below(&zones, camera.translation)
            .unwrap_or(camera.translation);
        (position, Quat::from_rotation_y(yaw))
    });
    let position = pose.0;
    launch.pose = Some(pose);
    sim.show_from = None;
    sim.shown = false;
    sim.centre_height = MAX_CENTRE_HEIGHT;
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

/// Takes the drone through the portal it crossed since `previous`, if any: to the exit's centre, with its attitude,
/// velocity and camera turned.
fn pass_portal(
    api: &Api,
    drone: &DronePtr,
    frame: &mut Frame,
    portals: &Portals,
    previous: Vec3,
    height: f32,
) {
    let position = Vec3::from_array(frame.position);
    let Some(Crossing { exit, turn, .. }) = portals.crossing(previous, position) else {
        return;
    };
    let velocity = turn * Vec3::from_array(frame.velocity);
    if velocity.dot(*exit.forward()) <= 0.0 {
        // it already bounced back off something behind the opening
        return;
    }
    let rotation = turn * Quat::from_array(frame.rotation);
    // clear of the plane by more than `height` can be wrong: behind it, the next frame would go straight back in
    let centre = exit.translation + exit.forward() * MAX_CENTRE_HEIGHT;
    drone.reset(api, (centre - rotation * Vec3::Y * height, rotation));
    // SAFETY: the caller holds SIM, and the array lives through the call.
    fpv::check("restoring exit velocity", unsafe {
        (api.drone_push)(drone.0, velocity.as_ref().as_ptr(), 1)
    });
    // this frame shows the new pose too
    let camera = &mut frame.camera;
    let offset = Vec3::from_array(camera.position) - position;
    camera.position = (centre + turn * offset).to_array();
    camera.rotation = (turn * Quat::from_array(camera.rotation)).to_array();
    frame.position = centre.to_array();
    frame.rotation = rotation.to_array();
    frame.velocity = velocity.to_array();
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
                if height >= 0.0 {
                    // the least: the drone may bounce at the launch
                    sim.centre_height = sim.centre_height.min(height);
                }
            }
        } else if !replay && time.elapsed_secs_f64() >= launch.hold_until {
            // a respawn jumps: that isn't a crossing (the hold covers it)
            pass_portal(api, drone, frame, &portals, previous, sim.centre_height);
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
    let Some(api) = fpv.api() else {
        return;
    };
    let paused = *mode.get() != CamMode::Drone || *menu.get() != MenuState::Closed;
    if *applied != Some(paused) {
        *applied = Some(paused);
        unsafe { (api.set_paused)(paused as i32) };
    }
}
