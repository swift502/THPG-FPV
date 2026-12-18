//! Frame rate readout and the free camera label.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
    text::{FontSize, FontSource},
};

use crate::drone::CamMode;

/// The menus' font.
#[derive(Resource)]
struct HudFont(Handle<Font>);

impl FromWorld for HudFont {
    fn from_world(world: &mut World) -> Self {
        Self(
            std::fs::read("C:/Windows/Fonts/segoeui.ttf")
                .map(|bytes| {
                    world
                        .resource_mut::<Assets<Font>>()
                        .add(Font::from_bytes(bytes))
                })
                .unwrap_or_default(),
        )
    }
}

/// The translucent black box behind HUD texts (FPS, free camera, lighting bake).
pub fn hud_box() -> BackgroundColor {
    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.8))
}

fn hud_text(content: impl Into<String>, font: &HudFont, size: f32) -> impl Bundle {
    (
        Text::new(content),
        TextFont {
            font: FontSource::Handle(font.0.clone()),
            font_size: FontSize::Px(size),
            ..default()
        },
    )
}

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .init_resource::<HudSettings>()
        .init_resource::<HudFont>()
        .add_systems(Startup, setup)
        .add_systems(OnEnter(CamMode::Free), free_label)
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

fn visibility(settings: Res<HudSettings>, mut fps: Single<&mut Visibility, With<FpsBox>>) {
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
struct FpsBox;

#[derive(Component)]
struct FpsText;

fn setup(mut commands: Commands, font: Res<HudFont>) {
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
        children![(FpsText, hud_text("", &font, 16.0))],
    ));
}

/// "Free camera mode", top centre while in the free camera.
fn free_label(mut commands: Commands, font: Res<HudFont>) {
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
            children![hud_text("Free camera mode", &font, 22.0)],
        )],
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
