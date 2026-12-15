//! Motor sound: loops recorded at 0, 25, 50, 75 and 100 % throttle. The two
//! nearest the motor output are crossfaded (equal power) and pitched with it.
//! The mixing and resampling happen per sample in the audio thread
//! ([`MotorVoice`]), so pitch follows the motor continuously; Bevy's
//! `set_speed` only takes effect when a looping clip restarts.

use std::{
    f32::consts::FRAC_PI_2,
    num::NonZero,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

use bevy::{
    audio::{AddAudioSource, ChannelCount, Decodable, Sample, SampleRate, Source},
    prelude::*,
};

use crate::{
    drone::{CamMode, DroneStatus},
    menu::MenuState,
};

/// Loops and the motor output they were recorded at, ascending.
const LAYERS: [(&str, f32); 3] = [("0percent", 0.0), ("25percent", 0.25), ("100percent", 1.0)];
/// Overall motor volume.
const VOLUME: f32 = 0.8;
/// Playback speed change per unit of motor output away from a loop's recorded level.
const PITCH: f32 = 0.5;
/// Smoothing time constant of level and gain in the audio thread, s.
const SMOOTHING: f32 = 0.03;

pub fn plugin(app: &mut App) {
    app.init_resource::<AudioSettings>()
        .add_audio_source::<MotorMix>()
        .add_systems(Startup, load_layers)
        .add_systems(Update, (start_voice, motor_sound));
}

#[derive(Resource)]
pub struct AudioSettings {
    /// Master volume, 0..1.
    pub volume: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { volume: 1.0 }
    }
}

/// Targets the audio thread glides to.
#[derive(Default)]
struct Params {
    level: AtomicU32,
    gain: AtomicU32,
}

#[derive(Resource)]
struct Motor {
    clips: Vec<Handle<AudioSource>>,
    params: Arc<Params>,
    started: bool,
}

#[derive(Asset, TypePath)]
struct MotorMix {
    /// Mono samples of each layer.
    layers: Arc<Vec<Vec<f32>>>,
    rate: SampleRate,
    params: Arc<Params>,
}

impl Decodable for MotorMix {
    type Decoder = MotorVoice;

    fn decoder(&self) -> MotorVoice {
        MotorVoice {
            positions: vec![0.0; self.layers.len()],
            layers: self.layers.clone(),
            rate: self.rate,
            params: self.params.clone(),
            level: 0.0,
            gain: 0.0,
            k: 1.0 - (-1.0 / (SMOOTHING * self.rate.get() as f32)).exp(),
        }
    }
}

struct MotorVoice {
    layers: Arc<Vec<Vec<f32>>>,
    positions: Vec<f32>,
    rate: SampleRate,
    params: Arc<Params>,
    level: f32,
    gain: f32,
    k: f32,
}

impl Iterator for MotorVoice {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        let level = f32::from_bits(self.params.level.load(Relaxed));
        let gain = f32::from_bits(self.params.gain.load(Relaxed));
        self.level += (level - self.level) * self.k;
        self.gain += (gain - self.gain) * self.k;

        // the pair of loops around the level, and how far it is from the lower one
        let upper = LAYERS[1..]
            .iter()
            .position(|l| self.level <= l.1)
            .unwrap_or(LAYERS.len() - 2)
            + 1;
        let (lo, hi) = (LAYERS[upper - 1].1, LAYERS[upper].1);
        let t = ((self.level - lo) / (hi - lo)).clamp(0.0, 1.0);
        let mut out = 0.0;
        for (i, (clip, at)) in self.layers.iter().zip(&mut self.positions).enumerate() {
            let weight = match i {
                _ if i == upper => t,
                _ if i + 1 == upper => 1.0 - t,
                _ => 0.0,
            };
            let speed = (1.0 + (self.level - LAYERS[i].1) * PITCH).max(0.1);
            let len = clip.len() as f32;
            let a = *at as usize;
            let t = *at - a as f32;
            let sample = clip[a] + (clip[(a + 1) % clip.len()] - clip[a]) * t;
            out += sample * (weight * FRAC_PI_2).sin();
            *at = (*at + speed) % len;
        }
        Some(out * self.gain * VOLUME)
    }
}

impl Source for MotorVoice {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        NonZero::<u16>::MIN
    }
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn load_layers(mut commands: Commands, assets: Res<AssetServer>) {
    commands.insert_resource(Motor {
        clips: LAYERS
            .iter()
            .map(|(name, _)| assets.load(format!("data://audio/{name}.flac")))
            .collect(),
        params: default(),
        started: false,
    });
}

/// Once the clips are loaded, decodes them to mono and starts the voice.
fn start_voice(
    mut commands: Commands,
    mut motor: ResMut<Motor>,
    clips: Res<Assets<AudioSource>>,
    mut mixes: ResMut<Assets<MotorMix>>,
) {
    if motor.started {
        return;
    }
    let Some(sources) = motor
        .clips
        .iter()
        .map(|h| clips.get(h))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    motor.started = true;
    let mut rate = None;
    let layers = sources
        .iter()
        .map(|source| {
            let decoder = source.decoder();
            let channels = decoder.channels().get() as usize;
            rate.get_or_insert(decoder.sample_rate());
            let samples: Vec<f32> = decoder.collect();
            samples
                .chunks(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32)
                .collect()
        })
        .collect();
    let mix = mixes.add(MotorMix {
        layers: Arc::new(layers),
        rate: rate.unwrap(),
        params: motor.params.clone(),
    });
    commands.spawn(AudioPlayer(mix));
}

fn motor_sound(
    motor: Res<Motor>,
    settings: Res<AudioSettings>,
    status: Res<DroneStatus>,
    mode: Res<State<CamMode>>,
    menu: Res<State<MenuState>>,
) {
    let on = *mode.get() == CamMode::Drone && *menu.get() == MenuState::Closed;
    let p = &motor.params;
    p.level
        .store(status.motor.clamp(0.0, 1.0).to_bits(), Relaxed);
    p.gain
        .store((on as u8 as f32 * settings.volume).to_bits(), Relaxed);
}
