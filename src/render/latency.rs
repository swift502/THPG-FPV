//! Start input and simulation late enough to overlap the previous frame's rendering.
//! libfpv keeps polling the radio and advancing the drone while the main thread waits.
//! Dev builds log per-frame timings with THPG_LATENCY=1 or, for comparison
//! without the adaptive wait, THPG_LATENCY=baseline.

use bevy::{
    prelude::*,
    render::{RenderApp, pipelined_rendering::RenderExtractApp},
};
use std::time::{Duration, Instant};

/// The main thread finishes its update, waits for the previous render, then
/// extracts the new frame. Only the wait between these two instants is spare.
#[derive(Resource)]
struct Handoff {
    waiting: Instant,
    ready: Instant,
}

impl Handoff {
    fn slack(&self) -> Duration {
        self.ready.saturating_duration_since(self.waiting)
    }
}

/// Adjust slowly to normal fluctuations. Leave 600 µs for variable main
/// thread work and back off faster when the renderer is waiting for us.
fn next_offset(offset_us: f64, slack: Duration) -> f64 {
    let us = slack.as_micros() as f64;
    let adjustment = if us < 75.0 {
        -400.0
    } else {
        ((us - 600.0) * 0.1).min(200.0)
    };
    (offset_us + adjustment).clamp(0.0, 16_000.0)
}

pub fn plugin(app: &mut App) {
    if app.get_sub_app(RenderExtractApp).is_none() {
        return;
    }
    let now = Instant::now();
    app.insert_resource(Handoff {
        waiting: now,
        ready: now,
    });
    #[cfg(feature = "dev")]
    let mode = std::env::var("THPG_LATENCY").unwrap_or_default();
    #[cfg(feature = "dev")]
    if matches!(mode.as_str(), "1" | "baseline") {
        diagnostics::install(app);
    }

    // RenderApp.extract runs on the main thread as soon as the render world
    // returns. Keep Bevy's normal synchronization and main-thread executor.
    let render = app.sub_app_mut(RenderApp);
    let mut extract = render.take_extract().expect("Bevy render extraction");
    render.set_extract(move |main, sub| {
        main.resource_mut::<Handoff>().ready = Instant::now();
        extract(main, sub);
    });

    let sync = app.sub_app_mut(RenderExtractApp);
    let mut handoff = sync.take_extract().expect("Bevy pipelined rendering");
    // Reserve the final 700 µs for a precise wakeup on Windows.
    let sleeper = spin_sleep::SpinSleeper::new(700_000);
    let mut offset_us = 0.0;
    sync.set_extract(move |main, sub| {
        main.resource_mut::<Handoff>().waiting = Instant::now();
        handoff(main, sub);
        #[cfg(feature = "dev")]
        if mode == "baseline" {
            return;
        }

        // Rendering has started. Wait before the next event loop. Count
        // extraction time towards the delay to limit jitter.
        let frame = main.resource::<Handoff>();
        offset_us = next_offset(offset_us, frame.slack());
        sleeper.sleep_until(frame.ready + Duration::from_micros(offset_us as u64));
    });
}

#[cfg(feature = "dev")]
pub use diagnostics::Sample;

#[cfg(feature = "dev")]
mod diagnostics {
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

    pub fn install(app: &mut App) {
        app.init_resource::<Sample>()
            .add_systems(First, |mut stamp: ResMut<Sample>| {
                stamp.start = Some(Instant::now());
                stamp.pose = None;
            });
        app.sub_app_mut(RenderApp)
            .add_systems(ExtractSchedule, copy_sample)
            .add_systems(
                Render,
                observe
                    .after(RenderSystems::Render)
                    .before(RenderSystems::Cleanup),
            );
    }

    fn copy_sample(
        mut commands: Commands,
        stamp: Extract<Res<Sample>>,
        frame: Extract<Res<Handoff>>,
    ) {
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
        let lead = (frame.extracted - sample).as_micros();
        queue.on_submitted_work_done(move || {
            let done = Instant::now();
            info!(
                "latency_us {kind} wait={wait} extract={lead} present={} done={} frame={} period={period}",
                (present - sample).as_micros(),
                (done - sample).as_micros(),
                (done - start).as_micros()
            );
        });
        let _ = worker
            .get_or_insert_with(|| poll(device.clone()))
            .try_send(());
    }
}
