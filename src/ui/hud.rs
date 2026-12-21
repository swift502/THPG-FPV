//! The HUD: frame rate readout, free camera label and the lighting bake progress bar, each on a translucent black
//! box. The pause menu's Debug section turns the readout and the bar on.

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
                padding: UiRect::axes(px(12.0), px(5.0)),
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

/// Smoothed FPS and frame time, top right. `THPG_FPS_LOG=<seconds>` also logs it
/// every second and quits after that many seconds (for measurements).
fn fps(
    diagnostics: Res<DiagnosticsStore>,
    time: Res<Time>,
    mut text: Single<&mut Text, With<FpsText>>,
    mut exit: MessageWriter<AppExit>,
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
    text.0 = format!("{fps:.0} FPS  {ms:.1} ms");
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
    let Some(p) = progress.0.filter(|_| settings.bake) else {
        **bar = Visibility::Hidden;
        return;
    };
    **bar = Visibility::Inherited;
    fill.width = percent(p * 100.0);
    label.0 = format!("Baking lighting  {:.0}%", p * 100.0);
}
