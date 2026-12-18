//! Frame rate readout.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

use crate::world::{WorldManifest, detail_counts};

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .init_resource::<HudSettings>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (fps, visibility.run_if(resource_changed::<HudSettings>)),
        );
}

/// Which overlays show; the pause menu edits them.
#[derive(Resource, Clone, Copy)]
pub struct HudSettings {
    pub fps: bool,
    /// The lighting bake progress bar (drawn by the menu module).
    pub bake: bool,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            fps: false,
            bake: false,
        }
    }
}

fn visibility(settings: Res<HudSettings>, mut fps: Single<&mut Visibility, With<FpsText>>) {
    let show = |on| {
        if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    };
    **fps = show(settings.fps);
}

#[derive(Component)]
struct FpsText;

fn setup(mut commands: Commands) {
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

/// Smoothed FPS and frame time, how many world segments show full detail or LOD, top right. `THPG_FPS_LOG=<seconds>` also logs it
/// every second and quits after that many seconds (for measurements).
fn fps(
    diagnostics: Res<DiagnosticsStore>,
    time: Res<Time>,
    mut text: Single<&mut Text, With<FpsText>>,
    mut exit: MessageWriter<AppExit>,
    manifest: Res<WorldManifest>,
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
    let (full, lod) = detail_counts(&manifest, camera.translation());
    text.0 = format!("{fps:.0} FPS  {ms:.1} ms\n{full} full detail, {lod} LOD");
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
