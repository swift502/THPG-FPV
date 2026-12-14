//! On-screen controls help and frame rate.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

use crate::{
    camera::ExposureCompensation,
    drone::{CamMode, DroneCam, DroneStatus},
    world::LodMode,
};

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .init_resource::<HudSettings>()
        .add_systems(Startup, setup)
        .add_systems(Update, (update, fps, visibility.run_if(resource_changed::<HudSettings>)));
}

/// Which overlays show; the pause menu edits them.
#[derive(Resource, Clone, Copy)]
pub struct HudSettings {
    pub fps: bool,
    pub help: bool,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self { fps: true, help: true }
    }
}

fn visibility(
    settings: Res<HudSettings>,
    mut help: Single<&mut Visibility, (With<HelpText>, Without<FpsText>)>,
    mut fps: Single<&mut Visibility, With<FpsText>>,
) {
    let show = |on| if on { Visibility::Inherited } else { Visibility::Hidden };
    **help = show(settings.help);
    **fps = show(settings.fps);
}

#[derive(Component)]
struct HelpText;

#[derive(Component)]
struct FpsText;

fn setup(mut commands: Commands) {
    commands.spawn((
        HelpText,
        Text::default(),
        Node {
            position_type: PositionType::Absolute,
            bottom: px(10.0),
            left: px(10.0),
            ..default()
        },
    ));
    commands.spawn((
        FpsText,
        Text::default(),
        Node {
            position_type: PositionType::Absolute,
            top: px(10.0),
            right: px(10.0),
            ..default()
        },
    ));
}

/// Smoothed FPS and frame time, top right. `THPG_FPS_LOG=<seconds>` also logs it
/// every second and quits after that many seconds (for measurements).
fn fps(
    diagnostics: Res<DiagnosticsStore>,
    time: Res<Time>,
    mut text: Single<&mut Text, With<FpsText>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(fps) = diagnostics.get(&FrameTimeDiagnosticsPlugin::FPS).and_then(|d| d.smoothed()) else { return };
    let ms = diagnostics.get(&FrameTimeDiagnosticsPlugin::FRAME_TIME).and_then(|d| d.smoothed()).unwrap_or(0.0);
    text.0 = format!("{fps:.0} FPS  {ms:.1} ms");
    let t = time.elapsed_secs();
    if let Some(limit) = std::env::var("THPG_FPS_LOG").ok().and_then(|v| v.parse::<f32>().ok())
        && (t - time.delta_secs()).floor() != t.floor()
    {
        info!("fps {fps:.1} frame {ms:.2} ms");
        if t > limit {
            exit.write(AppExit::Success);
        }
    }
}

fn update(
    mode: Res<LodMode>,
    ev: Res<ExposureCompensation>,
    cam_mode: Res<State<CamMode>>,
    drone: Res<DroneStatus>,
    cam: Res<DroneCam>,
    mut help: Single<&mut Text, With<HelpText>>,
) {
    if !mode.is_changed() && !ev.is_changed() && !cam_mode.is_changed() && !drone.is_changed() && !cam.is_changed() {
        return;
    }
    let common = format!(
        "Menu: Esc   LOD: {} [L]   Exposure: {:+.1} EV [+/-]   Unlit: U   Report: F",
        mode.label(),
        ev.0,
    );
    help.0 = match cam_mode.get() {
        CamMode::Free => format!(
            "{common}   Sun: arrows\n\
             Fly: WASD, Q/E down/up, Shift fast, hold right mouse (or M) to look   Drone: Space"
        ),
        CamMode::Drone => {
            let sticks = if drone.connected {
                format!(
                    "roll {:+.2}  pitch {:+.2}  throttle {:+.2}  yaw {:+.2}",
                    drone.roll, drone.pitch, drone.throttle, drone.yaw
                )
            } else {
                "no transmitter connected".into()
            };
            format!(
                "{common}\n\
                 DRONE (acro) [Space: free camera]   FOV {:.0}° [left/right]   Camera tilt {:.0}° [up/down]\n\
                 {:.0} km/h   {sticks}",
                cam.fov,
                cam.tilt,
                drone.speed * 3.6,
            )
        }
    };
}
