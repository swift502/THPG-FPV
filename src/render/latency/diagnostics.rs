//! Dev-only timings. THPG_LATENCY=1 logs pacing and pose-to-GPU latency.
//! Use v4 for the previous two limiters or baseline for render pacing alone.
use super::*;
use bevy::render::{
    Extract, ExtractSchedule, Render, RenderSystems,
    render_resource::PollType,
    renderer::{RenderDevice, RenderQueue},
};
use std::sync::mpsc::{SyncSender, sync_channel};

#[derive(Resource, Clone, Copy, Default)]
pub struct Sample {
    start: Option<Instant>,
    pub pose: Option<Instant>,
}

#[derive(Resource)]
struct Frame {
    stamp: Sample,
    wait: Duration,
    extracted: Instant,
}

#[derive(Resource, Default)]
struct Submission(Option<Instant>);

pub fn install(app: &mut App, legacy: bool) {
    if legacy {
        use bevy_framepace::{FramepacePlugin, FramepaceSettings, Limiter};
        app.add_plugins(FramepacePlugin).add_systems(
            Update,
            |settings: Res<DisplaySettings>, mut pacing: ResMut<FramepaceSettings>| {
                if settings.is_changed() {
                    pacing.limiter = match settings.fps_cap {
                        0 => Limiter::Off,
                        fps => Limiter::from_framerate(f64::from(fps)),
                    };
                }
            },
        );
    }
    app.init_resource::<Sample>().add_systems(
        First,
        (|mut stamp: ResMut<Sample>| {
            stamp.start = Some(Instant::now());
            stamp.pose = None;
        })
        .after(TimeSystems),
    );
    app.sub_app_mut(RenderApp)
        .init_resource::<Submission>()
        .add_systems(
            RenderGraph,
            (|mut submit: ResMut<Submission>| {
                submit.0 = Some(Instant::now());
            })
            .after(RenderGraphSystems::Render)
            .after(pace_submit)
            .before(RenderGraphSystems::Submit),
        )
        .add_systems(ExtractSchedule, copy_sample)
        .add_systems(
            Render,
            observe
                .after(RenderSystems::Render)
                .before(RenderSystems::Cleanup),
        );
}

fn copy_sample(mut commands: Commands, stamp: Extract<Res<Sample>>, frame: Extract<Res<Handoff>>) {
    commands.insert_resource(Frame {
        stamp: **stamp,
        wait: frame.slack(),
        extracted: Instant::now(),
    });
}

// Poll separately so completion is observed between submissions. The callback
// runs after GPU completion. Scanout and controller delay are external.
fn poll(device: RenderDevice) -> SyncSender<()> {
    let (tx, rx) = sync_channel(1);
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            while let Ok(status) = device.poll(PollType::Poll) {
                if status.is_queue_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_micros(250));
            }
        }
    });
    tx
}

fn observe(
    frame: Res<Frame>,
    submission: Res<Submission>,
    queue: Res<RenderQueue>,
    device: Res<RenderDevice>,
    mut worker: Local<Option<SyncSender<()>>>,
    mut previous: Local<Option<Instant>>,
) {
    let Some(start) = frame.stamp.start else {
        return;
    };
    let sample = frame.stamp.pose.unwrap_or(start);
    let kind = if frame.stamp.pose.is_some() {
        "drone"
    } else {
        "app"
    };
    let present = Instant::now();
    let period = previous
        .replace(sample)
        .map_or(0, |t| (sample - t).as_micros());
    let wait = frame.wait.as_micros();
    let sent = submission
        .0
        .unwrap_or(present)
        .saturating_duration_since(sample)
        .as_micros();
    let lead = (frame.extracted - sample).as_micros();
    queue.on_submitted_work_done(move || {
        let done = Instant::now();
        info!(
            "latency_us {kind} wait={wait} extract={lead} present={} done={} frame={} period={period} sent={sent}",
            (present - sample).as_micros(),
            (done - sample).as_micros(),
            (done - start).as_micros()
        );
    });
    let _ = worker
        .get_or_insert_with(|| poll(device.clone()))
        .try_send(());
}
