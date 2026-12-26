//! Water sounds at points in the map (`water_sounds.json`, placed in `inspect::water`). Each plays its loop in
//! stereo, panned by where it is from the camera and fading out to silence at its radius; no Doppler. They play
//! wherever the ambient loop does, under the same Environment volume. Silent in screenshot runs.

use std::{
    f32::consts::FRAC_PI_4,
    num::NonZero,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use bevy::{
    audio::{AddAudioSource, ChannelCount, Decodable, Sample, SampleRate, Source},
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::{fpv::audio::AudioSettings, paths, screenshot::ScreenshotRequest};

/// A loop's gain at its centre at full volume.
const MAX_GAIN: f32 = 0.2;
/// How much of the far ear a sound fully to one side loses: 1 would silence it.
const PAN: f32 = 0.8;
/// Closer than this (metres) the pan narrows, so it doesn't jump from ear to ear when flying through.
const PAN_NEAR: f32 = 2.0;
/// The share of the way to a new gain each sample frame takes (about 20 ms), so changes don't click.
const SMOOTH: f32 = 0.001;
/// How far past its radius a loop keeps playing (silently), so it doesn't restart at the edge.
const KEEP: f32 = 2.0;
/// The bank's water loops are two MP3 frames longer than the sound they repeat, so as decoded they have a gap at
/// both ends. The loop is the sound's length from `LOOP_START` (samples; past the decoder's warm-up).
const PADDING: usize = 2 * 1152;
const LOOP_START: usize = 576;
/// Samples over which the loop's end blends into its start: the two differ by the MP3 encoding's error.
const SEAM: usize = 256;

#[derive(Clone, Serialize, Deserialize)]
pub struct WaterSound {
    pub position: [f32; 3],
    /// Metres at which it has faded out.
    pub radius: f32,
    /// A file name in `sounds/water`, without `.mp3`.
    pub sound: String,
}

/// `water_sounds.json`.
#[derive(Resource, Serialize, Deserialize)]
pub struct WaterSounds(pub Vec<WaterSound>);

impl WaterSounds {
    const FILE: &str = "water_sounds.json";

    fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/water_sounds.json"))
    }

    #[cfg(feature = "dev")]
    pub fn save(&self) -> std::io::Result<()> {
        paths::write_json(Self::FILE, self)
    }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(WaterSounds::load())
        .add_audio_source::<Loop>()
        .add_systems(
            Update,
            (start, play, mix)
                .chain()
                .run_if(not(resource_exists::<ScreenshotRequest>)),
        );
}

/// The left and right gain, as `f32` bits: set each frame, read on the audio thread.
#[derive(Default)]
struct Gains([AtomicU32; 2]);

/// A mono loop played in stereo at `gains`.
#[derive(Asset, TypePath)]
struct Loop {
    samples: Arc<[Sample]>,
    rate: SampleRate,
    gains: Arc<Gains>,
}

/// The seamless loop in a decoded water sound.
fn seamless(decoded: &[Sample]) -> Arc<[Sample]> {
    let length = decoded.len().saturating_sub(PADDING);
    if length < SEAM {
        return decoded.into();
    }
    let mut samples = decoded[LOOP_START..LOOP_START + length].to_vec();
    let after = &decoded[LOOP_START + length..];
    for (i, (start, &end)) in samples.iter_mut().zip(&after[..SEAM]).enumerate() {
        *start = end.lerp(*start, i as f32 / SEAM as f32);
    }
    samples.into()
}

struct LoopVoice {
    samples: Arc<[Sample]>,
    rate: SampleRate,
    at: usize,
    gains: Arc<Gains>,
    /// The gains now, on their way to `gains`.
    now: [f32; 2],
    /// The right sample of the frame whose left one was just given.
    right: Option<Sample>,
}

impl Decodable for Loop {
    type Decoder = LoopVoice;

    fn decoder(&self) -> LoopVoice {
        LoopVoice {
            samples: self.samples.clone(),
            rate: self.rate,
            at: 0,
            gains: self.gains.clone(),
            now: [0.0; 2],
            right: None,
        }
    }
}

impl Iterator for LoopVoice {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if let Some(right) = self.right.take() {
            return Some(right);
        }
        // it loops here: Bevy's own looping would keep the first pass, gains and all
        let sample = *self.samples.get(self.at)?;
        self.at = (self.at + 1) % self.samples.len();
        for (now, target) in self.now.iter_mut().zip(&self.gains.0) {
            *now += (f32::from_bits(target.load(Ordering::Relaxed)) - *now) * SMOOTH;
        }
        self.right = Some(sample * self.now[1]);
        Some(sample * self.now[0])
    }
}

impl Source for LoopVoice {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        NonZero::new(2).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// A water sound within earshot: the one of `WaterSounds` at `position` with `sound`.
#[derive(Component)]
struct Voice {
    position: [f32; 3],
    sound: String,
    mp3: Handle<AudioSource>,
    gains: Arc<Gains>,
}

impl Voice {
    fn is(&self, water: &WaterSound) -> bool {
        self.position == water.position && self.sound == water.sound
    }
}

/// Adds voices for the sounds that came into range and drops those that left it or were edited away.
fn start(
    mut commands: Commands,
    camera: Single<&Transform, With<Camera3d>>,
    sounds: Res<WaterSounds>,
    assets: Res<AssetServer>,
    voices: Query<(Entity, &Voice)>,
) {
    let eye = camera.translation;
    let distance = |water: &WaterSound| eye.distance(water.position.into());
    for (entity, voice) in &voices {
        let kept = sounds
            .0
            .iter()
            .any(|w| voice.is(w) && distance(w) < w.radius + KEEP);
        if !kept {
            commands.entity(entity).despawn();
        }
    }
    for water in &sounds.0 {
        if distance(water) < water.radius && !voices.iter().any(|(_, v)| v.is(water)) {
            commands.spawn(Voice {
                position: water.position,
                sound: water.sound.clone(),
                mp3: assets.load(format!("sounds/water/{}.mp3", water.sound)),
                gains: default(),
            });
        }
    }
}

/// Starts each new voice once its file has loaded.
fn play(
    mut commands: Commands,
    files: Res<Assets<AudioSource>>,
    mut loops: ResMut<Assets<Loop>>,
    silent: Query<(Entity, &Voice), Without<AudioPlayer<Loop>>>,
) {
    for (entity, voice) in &silent {
        if let Some(mp3) = files.get(&voice.mp3) {
            let decoder = mp3.decoder();
            let rate = decoder.sample_rate();
            let player = AudioPlayer(loops.add(Loop {
                samples: seamless(&decoder.collect::<Vec<_>>()),
                rate,
                gains: voice.gains.clone(),
            }));
            commands.entity(entity).insert(player);
        }
    }
}

/// Sets each voice's gains from where its sound is.
fn mix(
    camera: Single<&Transform, With<Camera3d>>,
    sounds: Res<WaterSounds>,
    settings: Res<AudioSettings>,
    voices: Query<&Voice>,
) {
    for voice in &voices {
        let Some(water) = sounds.0.iter().find(|w| voice.is(w)) else {
            continue;
        };
        let local = camera.rotation.inverse() * (Vec3::from(water.position) - camera.translation);
        let distance = local.length();
        let near = (1.0 - distance / water.radius).max(0.0);
        let gain = near * near * MAX_GAIN * settings.volume * settings.environment;
        // equal power: -1 (left) to 1 (right) over a quarter turn
        let pan = local.x / distance.max(PAN_NEAR) * PAN;
        let (right, left) = ((pan + 1.0) * FRAC_PI_4).sin_cos();
        for (target, side) in voice.gains.0.iter().zip([left, right]) {
            target.store((gain * side).to_bits(), Ordering::Relaxed);
        }
    }
}
