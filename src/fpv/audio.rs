//! The drone's sound, from libfpv: motors, props, wind, Betaflight's beeper. libfpv mixes it on
//! its own; an endless audio source pulls the stereo samples on Bevy's audio thread
//! (`fpv_audio_read`, thread-safe). Silent outside drone mode and in the pause menu.

use std::{num::NonZero, time::Duration};

use bevy::{
    audio::{AddAudioSource, ChannelCount, Decodable, Sample, SampleRate, Source, Volume},
    prelude::*,
};

use crate::{fpv, fpv::drone::CamMode, ui::menu::MenuState};

/// The format libfpv's audio is configured to.
const RATE: u32 = 44100;
const CHANNELS: u16 = 2;
/// Frames read from libfpv at a time.
const CHUNK: usize = 512;

pub fn plugin(app: &mut App) {
    app.init_resource::<AudioSettings>()
        .add_audio_source::<FpvSound>()
        .add_systems(Startup, start)
        .add_systems(Update, volume);
}

#[derive(Resource)]
pub struct AudioSettings {
    /// Overall volume, 0..1, over the two below.
    pub volume: f32,
    /// The drone's sound, 0..2 (1 as libfpv mixes it).
    pub drone: f32,
    /// The areas' ambient loops (`world/ambience.rs`), 0..2 of their `MAX_GAIN`.
    pub environment: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            drone: 1.0,
            environment: 1.0,
        }
    }
}

#[derive(Asset, TypePath)]
struct FpvSound;

/// On the player of libfpv's sound.
#[derive(Component)]
struct DronePlayer;

impl Decodable for FpvSound {
    type Decoder = FpvVoice;

    fn decoder(&self) -> FpvVoice {
        FpvVoice {
            buffer: vec![0.0; CHUNK * CHANNELS as usize],
            at: usize::MAX,
            len: 0,
        }
    }
}

struct FpvVoice {
    buffer: Vec<f32>,
    at: usize,
    len: usize,
}

impl Iterator for FpvVoice {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if self.at >= self.len {
            self.at = 0;
            self.len = self.buffer.len();
            match fpv::api() {
                Some(api) => {
                    // SAFETY: the buffer holds CHUNK interleaved frames
                    let frames =
                        unsafe { (api.audio_read)(self.buffer.as_mut_ptr(), CHUNK as u32) };
                    // fewer frames when libfpv has nothing yet: the rest is silence
                    self.buffer[frames as usize * CHANNELS as usize..].fill(0.0);
                }
                None => self.buffer.fill(0.0),
            }
        }
        let sample = self.buffer[self.at];
        self.at += 1;
        Some(sample)
    }
}

impl Source for FpvVoice {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        NonZero::new(CHANNELS).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        NonZero::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn start(mut commands: Commands, mut sounds: ResMut<Assets<FpvSound>>, fpv: Res<fpv::Fpv>) {
    let Some(api) = fpv::api().filter(|_| fpv.ready) else {
        return;
    };
    fpv::check("audio", unsafe {
        (api.audio_configure)(RATE, CHANNELS as u32)
    });
    commands.spawn((DronePlayer, AudioPlayer(sounds.add(FpvSound))));
}

/// Our volume and muting go on the player, leaving libfpv's own mix (motors, beeps, wind; set in F8) alone.
fn volume(
    settings: Res<AudioSettings>,
    mode: Res<State<CamMode>>,
    menu: Res<State<MenuState>>,
    mut sinks: Query<&mut AudioSink, With<DronePlayer>>,
) {
    let on = *mode.get() == CamMode::Drone && *menu.get() == MenuState::Closed;
    let volume = Volume::Linear(if on {
        settings.volume * settings.drone
    } else {
        0.0
    });
    for mut sink in &mut sinks {
        if sink.volume() != volume {
            sink.set_volume(volume);
        }
    }
}
