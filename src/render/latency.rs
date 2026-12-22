//! Pace input, the drone pose and GPU submission from one frame clock.
//! Uncapped, use spare time measured at render handoff to sample input late.
//! libfpv keeps polling the radio and advancing the drone while we wait.

use super::camera::DisplaySettings;
use bevy::{
    prelude::*,
    render::{
        Extract, ExtractSchedule, RenderApp,
        pipelined_rendering::RenderExtractApp,
        renderer::{RenderGraph, RenderGraphSystems},
    },
    time::{TimeSystems, TimeUpdateStrategy},
    window::{OnMonitor, PrimaryMonitor, PrimaryWindow},
};
use spin_sleep::SpinSleeper;
use std::time::{Duration, Instant};

#[cfg(feature = "dev")]
mod diagnostics;
#[cfg(feature = "dev")]
pub use diagnostics::Sample;

// Allow winit to collect events before First, then run input systems before
// reading libfpv. These offsets are inside the frame period. Missed slots
// run immediately, so the waits disappear under load.
const EVENTS: Duration = Duration::from_micros(300);
const POSE: Duration = Duration::from_micros(750);
fn sleep_until(target: Instant) {
    SpinSleeper::new(1_100_000).sleep_until(target);
}

#[derive(Resource, Default, Clone, Copy)]
pub struct Clock {
    update: Option<Instant>,
    period: Duration,
}

impl Clock {
    fn schedule(&mut self, now: Instant, period: Duration) {
        if period.is_zero() {
            *self = Self::default();
            return;
        }
        // Keep the absolute phase across small overruns. Never try to pay
        // back a stall or a cap change with a burst of short frames.
        let earliest = now - POSE;
        let next = match self.update {
            Some(last) if period.abs_diff(self.period) < period / 100 => {
                (last + period).max(earliest)
            }
            _ => earliest,
        };
        self.period = period;
        self.update = Some(next);
    }

    pub fn wait_for_pose(&self) {
        if let Some(update) = self.update {
            sleep_until(update + POSE);
        }
    }
}

// Bevy's automatic clock samples the end of the previous render. Use real
// elapsed time at the update itself so render jitter doesn't move the camera.
fn begin_update(clock: Res<Clock>, mut time: ResMut<TimeUpdateStrategy>) {
    if let Some(update) = clock.update {
        sleep_until(update);
        *time = TimeUpdateStrategy::ManualInstant(Instant::now());
    } else {
        *time = TimeUpdateStrategy::Automatic;
    }
}

#[derive(Resource, Default)]
struct Limit(Duration);

// Windows reports whole Hz through winit. On the primary monitor, prefer
// the compositor's fractional rate for close multiples (e.g. 2 x 59.95 Hz).
// This avoids a slow beat against scanout without blocking on vblank.
#[cfg(windows)]
fn refresh_hz() -> Option<f64> {
    use windows_sys::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    // SAFETY: DWM expects a null HWND and a zeroed, size-tagged output buffer.
    let mut info: DWM_TIMING_INFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<DWM_TIMING_INFO>() as u32;
    if unsafe { DwmGetCompositionTimingInfo(0, &mut info) } < 0 {
        return None;
    }
    let ratio = info.rateRefresh;
    Some(f64::from(ratio.uiNumerator) / f64::from(ratio.uiDenominator))
}

fn period(cap: u32, refresh: Option<f64>) -> Duration {
    if cap == 0 {
        return Duration::ZERO;
    }
    let fps = f64::from(cap);
    if let Some(hz) = refresh.filter(|hz| (24.0..=1000.0).contains(hz)) {
        let rate = hz * (fps / hz).round();
        if rate <= fps && rate >= fps * 0.9985 {
            return Duration::from_secs_f64(1.0 / rate);
        }
    }
    Duration::from_secs_f64(1.0 / fps)
}

fn update_limit(
    settings: Res<DisplaySettings>,
    window: Query<Ref<OnMonitor>, With<PrimaryWindow>>,
    primary: Query<(), With<PrimaryMonitor>>,
    mut limit: ResMut<Limit>,
    mut last: Local<Option<Instant>>,
) {
    let now = Instant::now();
    let monitor = window.single().ok();
    if !settings.is_changed()
        && !monitor.as_ref().is_some_and(|m| m.is_changed())
        && last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2))
    {
        return;
    }
    *last = Some(now);
    let primary_display = monitor.is_some_and(|m| primary.contains(m.0));
    #[cfg(windows)]
    let refresh = if primary_display && !settings.vsync && settings.fps_cap != 0 {
        refresh_hz()
    } else {
        None
    };
    #[cfg(not(windows))]
    let refresh = {
        let _ = primary_display;
        None
    };
    let next = period(settings.fps_cap, refresh);
    if limit.0.abs_diff(next) > Duration::from_micros(1) {
        debug!("frame period {next:?}, primary {primary_display}, refresh {refresh:?}");
    }
    limit.0 = next;
}

// Absorb short CPU fluctuations just before the render graph submits its
// command buffers. Only use time still available in this frame.
fn copy_clock(clock: Extract<Res<Clock>>, mut target: ResMut<Clock>) {
    *target = **clock;
}

fn pace_submit(clock: Res<Clock>, mut cost: Local<Duration>) {
    let Some(update) = clock.update else {
        *cost = Duration::ZERO;
        return;
    };
    let now = Instant::now();
    let elapsed = now.saturating_duration_since(update);
    if elapsed >= clock.period {
        return;
    }
    let average = if cost.is_zero() { elapsed } else { *cost };
    let delta = (elapsed.as_secs_f64() - average.as_secs_f64()).clamp(-0.001, 0.001);
    *cost = Duration::from_secs_f64(average.as_secs_f64() + delta * 0.04);
    let margin = Duration::from_micros(400);
    let target = update + (*cost + margin).min(clock.period);
    sleep_until(target.min(now + margin * 2));
}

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

    app.init_resource::<Clock>().init_resource::<Limit>();
    #[cfg(feature = "dev")]
    let mode = std::env::var("THPG_LATENCY").unwrap_or_default();
    #[cfg(feature = "dev")]
    let legacy = matches!(mode.as_str(), "baseline" | "v4");
    #[cfg(not(feature = "dev"))]
    let legacy = false;
    #[cfg(feature = "dev")]
    if legacy || mode == "1" {
        diagnostics::install(app, legacy);
    }

    if !legacy {
        app.add_systems(First, begin_update.before(TimeSystems))
            .add_systems(Last, update_limit);
    }
    let now = Instant::now();
    app.insert_resource(Handoff {
        waiting: now,
        ready: now,
    });

    let render = app.sub_app_mut(RenderApp);
    if !legacy {
        render
            .init_resource::<Clock>()
            .add_systems(ExtractSchedule, copy_clock)
            .add_systems(
                RenderGraph,
                pace_submit
                    .after(RenderGraphSystems::Render)
                    .before(RenderGraphSystems::Submit),
            );
    }
    // Preserve Bevy's normal main-thread work and render synchronization.
    let mut extract = render.take_extract().expect("Bevy render extraction");
    render.set_extract(move |main, sub| {
        main.resource_mut::<Handoff>().ready = Instant::now();
        extract(main, sub);
    });

    let sync = app.sub_app_mut(RenderExtractApp);
    let mut handoff = sync.take_extract().expect("Bevy pipelined rendering");
    let mut offset_us = 0.0;
    sync.set_extract(move |main, sub| {
        main.resource_mut::<Handoff>().waiting = Instant::now();
        handoff(main, sub);
        #[cfg(feature = "dev")]
        if mode == "baseline" {
            return;
        }

        let period = main.resource::<Limit>().0;
        let mut clock = main.resource_mut::<Clock>();
        clock.schedule(Instant::now(), period);
        if let Some(update) = clock.update {
            offset_us = 0.0;
            sleep_until(update - EVENTS);
        } else {
            let frame = main.resource::<Handoff>();
            offset_us = next_offset(offset_us, frame.slack());
            SpinSleeper::new(700_000)
                .sleep_until(frame.ready + Duration::from_micros(offset_us as u64));
        }
    });
}
