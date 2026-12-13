//! On-screen controls help and frame rate.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

use crate::{camera::ExposureCompensation, world::LodMode};

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .add_systems(Startup, setup)
        .add_systems(Update, (update, fps));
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
    mut help: Single<&mut Text, With<HelpText>>,
) {
    if !mode.is_changed() && !ev.is_changed() {
        return;
    }
    help.0 = format!(
        "LOD: {} [L]   Exposure: {:+.1} EV [+/-]   Sun: arrows   Unlit: U   Report: F\n\
         Fly: WASD, Q/E down/up, Shift fast, hold right mouse (or M) to look",
        mode.label(),
        ev.0,
    );
}
