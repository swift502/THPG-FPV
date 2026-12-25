//! The HUD: frame rate readout, free camera label and the lighting bake progress bar, each on a translucent black
//! box. The pause menu's Debug section turns the readout and the bar on. Timed runs (`THPG_FPS_LOG`)
//! log frame time, percentiles and bake progress.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

use crate::{
    fpv::drone::CamMode,
    render::gi::GiProgress,
    ui::{SLIDER_W, UiFonts, progress_bar, text},
};

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .init_resource::<HudSettings>()
        .init_resource::<UiFonts>()
        .add_systems(Startup, setup)
        .add_systems(OnEnter(CamMode::Free), free_label)
        .add_systems(
            Update,
            (
                fps,
                fps_visibility.run_if(resource_changed::<HudSettings>),
                bake_progress,
            ),
        );
    if let Some(seconds) = std::env::var("THPG_FPS_LOG")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        app.insert_resource(Benchmark {
            seconds,
            ..default()
        })
        .add_systems(Update, log_frames);
    }
}

#[derive(Resource, Default)]
pub(crate) struct Benchmark {
    seconds: f32,
    last: u32,
    frames: Vec<f32>,
}

/// THPG_FPS_LOG records real frame intervals in one-second windows, including stalls.
fn log_frames(
    progress: Res<GiProgress>,
    time: Res<Time<Real>>,
    mut log: ResMut<Benchmark>,
    mut exit: MessageWriter<AppExit>,
) {
    let t = time.elapsed_secs();
    if time.delta().is_zero() {
        return;
    }
    log.frames.push(time.delta_secs() * 1000.0);
    if t as u32 == log.last {
        return;
    }
    log.last = t as u32;
    let frames = &mut log.frames;
    frames.sort_unstable_by(f32::total_cmp);
    let n = frames.len();
    let mean = frames.iter().sum::<f32>() / n as f32;
    // A console write can block for over a frame on Windows. Keep it out
    // of the measured interval and flush the final summary before exit.
    let mut summary = format!(
        "fps {:.1} frame {mean:.2} ms p95 {:.2} ms p99 {:.2} ms max {:.2} ms ({n} frames)",
        1000.0 / mean,
        frames[n * 95 / 100],
        frames[n * 99 / 100],
        frames[n - 1]
    );
    if let Some(p) = progress.fraction {
        summary.push_str(&format!(" GI {:.2}%", p * 100.0));
    }
    frames.clear();
    let write = bevy::tasks::IoTaskPool::get().spawn(async move { info!("{summary}") });
    if t >= log.seconds {
        bevy::tasks::block_on(write);
        exit.write(AppExit::Success);
    } else {
        write.detach();
    }
}

/// Which overlays show; the pause menu edits them.
#[derive(Resource, Clone, Copy)]
pub struct HudSettings {
    pub fps: bool,
    /// The lighting bake progress bar.
    pub bake: bool,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            fps: false,
            bake: true,
        }
    }
}

/// The translucent black box behind HUD texts.
fn hud_box() -> BackgroundColor {
    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.8))
}

#[derive(Component)]
struct FpsBox;

#[derive(Component)]
struct FpsText;

#[derive(Component)]
struct BakeBar;

#[derive(Component)]
struct BakeFill;

#[derive(Component)]
struct BakeText;

fn setup(mut commands: Commands, f: Res<UiFonts>) {
    commands.spawn((
        FpsBox,
        Node {
            position_type: PositionType::Absolute,
            top: px(10.0),
            right: px(10.0),
            padding: UiRect::axes(px(8.0), px(3.0)),
            border_radius: BorderRadius::all(px(4.0)),
            ..default()
        },
        hud_box(),
        children![(FpsText, text("", &f.regular, 16.0, Color::WHITE))],
    ));
    // bottom centre while the lighting bakes
    commands.spawn((
        BakeBar,
        Visibility::Hidden,
        Pickable::IGNORE,
        Node {
            position_type: PositionType::Absolute,
            bottom: px(24.0),
            width: percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
        children![(
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(8.0),
                padding: UiRect::axes(px(12.0), px(8.0)),
                border_radius: BorderRadius::all(px(4.0)),
                ..default()
            },
            hud_box(),
            children![
                (BakeText, text("", &f.regular, 13.0, Color::WHITE)),
                progress_bar(px(SLIDER_W), BakeFill),
            ],
        )],
    ));
}

/// "Free camera mode", top centre while in the free camera.
fn free_label(mut commands: Commands, f: Res<UiFonts>) {
    commands.spawn((
        DespawnOnExit(CamMode::Free),
        Pickable::IGNORE,
        Node {
            position_type: PositionType::Absolute,
            // as far from the top as the lighting bake bar is from the bottom
            top: px(24.0),
            width: percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
        children![(
            Node {
                padding: UiRect::axes(px(20.0), px(10.0)),
                border_radius: BorderRadius::all(px(4.0)),
                ..default()
            },
            hud_box(),
            children![text("Free camera mode", &f.regular, 22.0, Color::WHITE)],
        )],
    ));
}

fn shown(on: bool) -> Visibility {
    if on {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

fn fps_visibility(settings: Res<HudSettings>, mut fps: Single<&mut Visibility, With<FpsBox>>) {
    **fps = shown(settings.fps);
}

/// Smoothed FPS and frame time, top right.
fn fps(
    diagnostics: Res<DiagnosticsStore>,
    settings: Res<HudSettings>,
    mut text: Single<&mut Text, With<FpsText>>,
) {
    if !settings.fps {
        return;
    }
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
    text.0 = format!("{fps:.0} FPS  {ms:.1} ms");
}

fn bake_progress(
    progress: Res<GiProgress>,
    settings: Res<HudSettings>,
    mut bar: Single<&mut Visibility, With<BakeBar>>,
    mut fill: Single<&mut Node, With<BakeFill>>,
    mut label: Single<&mut Text, With<BakeText>>,
) {
    if !progress.is_changed() && !settings.is_changed() {
        return;
    }
    let Some(p) = progress.fraction.filter(|_| settings.bake) else {
        **bar = Visibility::Hidden;
        return;
    };
    **bar = Visibility::Inherited;
    fill.width = percent(p * 100.0);
    label.0 = format!("Baking lighting  {:.0}%", p * 100.0);
}
