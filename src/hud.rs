//! On-screen controls help, frame rate and the drone crosshair.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

use crate::{
    camera::ExposureCompensation,
    drone::{CamMode, DroneCam, DroneStatus},
    world::{DetailDistance, LodMode, WorldManifest, detail_counts},
};

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .init_resource::<HudSettings>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                update,
                fps,
                visibility.run_if(resource_changed::<HudSettings>),
                crosshair_visibility.run_if(state_changed::<CamMode>),
            ),
        );
}

/// Which overlays show; the pause menu edits them.
#[derive(Resource, Clone, Copy)]
pub struct HudSettings {
    pub fps: bool,
    pub help: bool,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            fps: true,
            help: false,
        }
    }
}

fn visibility(
    settings: Res<HudSettings>,
    mut help: Single<&mut Visibility, (With<HelpText>, Without<FpsText>)>,
    mut fps: Single<&mut Visibility, With<FpsText>>,
) {
    let show = |on| {
        if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    };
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
    spawn_crosshair(&mut commands);
}

/// Smoothed FPS and frame time, and how many world segments show full detail or LOD, top right. `THPG_FPS_LOG=<seconds>` also logs it
/// every second and quits after that many seconds (for measurements).
fn fps(
    diagnostics: Res<DiagnosticsStore>,
    time: Res<Time>,
    mut text: Single<&mut Text, With<FpsText>>,
    mut exit: MessageWriter<AppExit>,
    (manifest, mode, detail): (Res<WorldManifest>, Res<LodMode>, Res<DetailDistance>),
    camera: Single<&GlobalTransform, With<Camera3d>>,
) {
    let Some(fps) = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
    else {
        return;
    };
    let ms = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let (full, lod) = detail_counts(&manifest, *mode, *detail, camera.translation());
    text.0 = format!("{fps:.0} FPS  {ms:.1} ms\nzones: {full} full detail, {lod} LOD");
    let t = time.elapsed_secs();
    if let Some(limit) = std::env::var("THPG_FPS_LOG")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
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
    if !mode.is_changed()
        && !ev.is_changed()
        && !cam_mode.is_changed()
        && !drone.is_changed()
        && !cam.is_changed()
    {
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

#[derive(Component)]
struct Crosshair;

/// Four ticks around a dot, white with a dark rim so it reads on any background.
fn spawn_crosshair(commands: &mut Commands) {
    const GAP: f32 = 5.0;
    const LEN: f32 = 11.0;
    const W: f32 = 4.0;
    let piece = |left: f32, top: f32, width: f32, height: f32| {
        (
            Node {
                position_type: PositionType::Absolute,
                left: px(left),
                top: px(top),
                width: px(width),
                height: px(height),
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(W / 2.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.9)),
            BorderColor::all(Color::srgba(0.0, 0.0, 0.0, 0.5)),
        )
    };
    commands
        .spawn((
            Crosshair,
            Visibility::Hidden,
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|ui| {
            ui.spawn(Node {
                width: px(0.0),
                height: px(0.0),
                ..default()
            })
            .with_children(|c| {
                let h = -W / 2.0;
                c.spawn(piece(h, h, W, W));
                c.spawn(piece(GAP, h, LEN, W));
                c.spawn(piece(-GAP - LEN, h, LEN, W));
                c.spawn(piece(h, GAP, W, LEN));
                c.spawn(piece(h, -GAP - LEN, W, LEN));
            });
        });
}

fn crosshair_visibility(
    mode: Res<State<CamMode>>,
    mut crosshair: Single<&mut Visibility, With<Crosshair>>,
) {
    **crosshair = if *mode.get() == CamMode::Drone {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
}
