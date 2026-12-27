//! The HUD, on see-through boxes: the frame rate readout (top right), the lighting bake's progress (bottom right),
//! and in the free camera its label (top centre) and key guide (bottom left). The pause menu's General tab turns
//! the readout and the progress on. Timed runs (`THPG_FPS_LOG`)
//! log frame time, percentiles and bake progress.

use bevy::{
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
    text::FontWeight,
};

use crate::{
    fpv::drone::CamMode,
    render::gi::GiProgress,
    ui::{
        ACCENT, FOAM, Gauge, HUD, LATTE, LINE, MILK, UiFonts, eyebrow, gauge, keycap, label, text,
    },
};

pub fn plugin(app: &mut App) {
    app.add_plugins(FrameTimeDiagnosticsPlugin::default())
        .init_resource::<HudSettings>()
        .init_resource::<UiFonts>()
        .add_systems(Startup, setup)
        .add_systems(OnEnter(CamMode::Free), free_camera)
        .add_systems(
            Update,
            (
                fps,
                fps_visibility.run_if(resource_changed::<HudSettings>),
                bake_progress,
            ),
        );
    if let Some(seconds) = crate::env::parse("THPG_FPS_LOG") {
        app.insert_resource(Benchmark {
            seconds,
            ..default()
        })
        .add_systems(Update, log_frames);
    }
}

#[derive(Resource, Default)]
pub struct Benchmark {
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

/// A see-through box at `node`'s place.
fn hud_box(mut node: Node) -> impl Bundle {
    node.position_type = PositionType::Absolute;
    node.border = UiRect::all(px(1.0));
    if node.border_radius == BorderRadius::default() {
        node.border_radius = BorderRadius::all(px(8.0));
    }
    (node, BackgroundColor(HUD), BorderColor::all(LINE))
}

#[derive(Component)]
struct FpsBox;

#[derive(Component)]
struct FpsText;

#[derive(Component)]
struct MsText;

#[derive(Component)]
struct BakeBox;

#[derive(Component)]
struct BakeFill;

#[derive(Component)]
struct BakeText;

#[derive(Component)]
struct BakeTitle;

fn setup(mut commands: Commands, f: Res<UiFonts>) {
    commands
        .spawn((
            FpsBox,
            hud_box(Node {
                top: px(16.0),
                right: px(16.0),
                column_gap: px(14.0),
                // digits sit a pixel above the line's middle
                padding: UiRect::new(px(12.0), px(12.0), px(7.0), px(5.0)),
                ..default()
            }),
        ))
        .with_children(|b| {
            for unit in ["FPS", "MS"] {
                b.spawn(Node {
                    column_gap: px(7.0),
                    ..default()
                })
                .with_children(|group| {
                    let mut value = group.spawn(text("", &f.mono, 14.0, MILK));
                    if unit == "FPS" {
                        value.insert(FpsText);
                    } else {
                        value.insert(MsText);
                    }
                    group.spawn(text(unit, &f.mono, 14.0, FOAM));
                });
            }
        });
    // bottom right while the lighting bakes
    commands
        .spawn((
            BakeBox,
            Visibility::Hidden,
            Pickable::IGNORE,
            hud_box(Node {
                right: px(16.0),
                bottom: px(16.0),
                width: px(244.0),
                flex_direction: FlexDirection::Column,
                row_gap: px(7.0),
                padding: UiRect::axes(px(18.0), px(16.0)),
                ..default()
            }),
        ))
        .with_children(|b| {
            b.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .with_children(|head| {
                head.spawn((BakeTitle, eyebrow(&f, "Baking lighting")));
                head.spawn((BakeText, text("", &f.mono, 12.0, FOAM)));
            });
            gauge(b, 20, BakeFill);
        });
}

/// The free camera's label and keys, while in it.
fn free_camera(mut commands: Commands, f: Res<UiFonts>) {
    commands
        .spawn((
            DespawnOnExit(CamMode::Free),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                top: px(16.0),
                width: percent(100.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(10.0),
                    // capitals sit a pixel above the line's middle; the right side allows for letter spacing
                    padding: UiRect::new(px(16.0), px(14.0), px(8.0), px(6.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(20.0)),
                    ..default()
                },
                BackgroundColor(HUD),
                BorderColor::all(LINE),
            ))
            .with_children(|b| {
                b.spawn((
                    Node {
                        width: px(8.0),
                        height: px(8.0),
                        bottom: px(1.0),
                        border_radius: BorderRadius::all(px(4.0)),
                        ..default()
                    },
                    BackgroundColor(ACCENT),
                ));
                b.spawn(label(
                    &f,
                    "FREE CAMERA",
                    15.0,
                    MILK,
                    FontWeight::NORMAL,
                    0.12,
                ));
            });
        });
    commands
        .spawn((
            DespawnOnExit(CamMode::Free),
            Pickable::IGNORE,
            hud_box(Node {
                left: px(16.0),
                bottom: px(16.0),
                flex_direction: FlexDirection::Column,
                row_gap: px(6.0),
                padding: UiRect::axes(px(18.0), px(16.0)),
                ..default()
            }),
        ))
        .with_children(|guide| {
            for (keys, action) in [
                (&["W", "A", "S", "D"][..], "Fly"),
                (&["Q", "E"], "Down / up"),
                (&["Shift"], "Speed up"),
                (&["Mouse wheel"], "Speed up / slow down"),
                (&["Space"], "Place drone"),
            ] {
                guide
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(5.0),
                        ..default()
                    })
                    .with_children(|line| {
                        for key in keys {
                            keycap(line, &f, key, None, 6.0, ());
                        }
                        line.spawn((
                            Node {
                                margin: UiRect::left(Val::Auto),
                                padding: UiRect::left(px(20.0)),
                                ..default()
                            },
                            children![label(&f, action, 13.0, LATTE, FontWeight::NORMAL, 0.0)],
                        ));
                    });
            }
        });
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
    mut fps_text: Single<&mut Text, With<FpsText>>,
    mut ms_text: Single<&mut Text, (With<MsText>, Without<FpsText>)>,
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
    fps_text.0 = format!("{fps:.0}");
    ms_text.0 = format!("{ms:.1}");
}

fn bake_progress(
    progress: Res<GiProgress>,
    settings: Res<HudSettings>,
    mut bar: Single<(&mut Visibility, &mut Node), (With<BakeBox>, Without<BakeFill>)>,
    mut fill: Single<(&mut Gauge, &mut Node), (With<BakeFill>, Without<BakeBox>)>,
    mut label: Single<&mut Text, (With<BakeText>, Without<BakeTitle>)>,
    mut title: Single<&mut Text, (With<BakeTitle>, Without<BakeText>)>,
) {
    if !progress.is_changed() && !settings.is_changed() {
        return;
    }
    let Some(p) = progress.fraction.filter(|_| settings.bake) else {
        *bar.0 = Visibility::Hidden;
        return;
    };
    *bar.0 = Visibility::Inherited;
    // loading and saving have no measure of their progress: just the title
    let alone = progress.loading || progress.saving;
    // alone, the title is centred by its capitals, which sit a pixel above the line's middle
    let shift = if alone { 1.0 } else { 0.0 };
    bar.1.padding = UiRect::new(px(18.0), px(18.0), px(16.0 + shift), px(16.0 - shift));
    let (gauge, node) = &mut *fill;
    gauge.0 = p;
    node.display = if alone { Display::None } else { Display::Flex };
    label.0 = if alone {
        String::new()
    } else {
        format!("{:.0}%", p * 100.0)
    };
    title.0 = if progress.saving {
        "SAVING LIGHTING CACHE"
    } else if progress.loading {
        "LOADING LIGHTING"
    } else {
        "BAKING LIGHTING"
    }
    .into();
}
