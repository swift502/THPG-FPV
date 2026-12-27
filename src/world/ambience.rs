//! The ambient loop where the camera is: that of the first sound box around it (`sound_boxes.json`,
//! drawn in `inspect::sounds`), else its segment's (`ambience.json`). Crossfaded when that
//! changes, except in spawn selection, whose fade takes [`SPAWN_FADE`]. Plays in the pause menu too, so its volume slider can be
//! heard.
//! Silent in screenshot runs.

use std::collections::HashMap;

use bevy::{
    audio::{AudioSink, Volume},
    ecs::system::SystemParam,
    prelude::*,
};
use serde::{Deserialize, Serialize};

use crate::{
    fpv::{audio::AudioSettings, drone::CamMode},
    paths,
    screenshot::ScreenshotRequest,
    world::zones::{CurrentZone, Segments},
};

/// Seconds to fade a loop fully in or out.
const FADE: f32 = 2.0;
/// The same in spawn selection, which jumps between places.
const SPAWN_FADE: f32 = 0.1;
/// The loops' gain at full volume: as stored they drown the drone.
const MAX_GAIN: f32 = 0.1;

/// A box where `sound` plays instead of the segment's loop.
#[derive(Clone, Serialize, Deserialize)]
pub struct SoundBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// A file name in `sounds/ambience`, without `.mp3`.
    pub sound: String,
}

impl SoundBox {
    /// The box between two opposite corners.
    pub fn new(a: Vec3, b: Vec3, sound: &str) -> Self {
        Self {
            min: a.min(b).to_array(),
            max: a.max(b).to_array(),
            sound: sound.to_owned(),
        }
    }

    pub fn contains(&self, p: Vec3) -> bool {
        p.cmpge(self.min.into()).all() && p.cmple(self.max.into()).all()
    }

    pub fn centre(&self) -> Vec3 {
        (Vec3::from(self.min) + Vec3::from(self.max)) / 2.0
    }
}

/// `sound_boxes.json`.
#[derive(Resource, Serialize, Deserialize)]
pub struct SoundBoxes(pub Vec<SoundBox>);

impl SoundBoxes {
    const FILE: &str = "sound_boxes.json";

    fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/sound_boxes.json"))
    }

    pub fn save(&self) -> std::io::Result<()> {
        paths::write_json(Self::FILE, self)
    }

    /// The first box around `p`.
    pub fn at(&self, p: Vec3) -> Option<usize> {
        self.0.iter().position(|b| b.contains(p))
    }
}

/// `ambience.json`: each world segment's loop, a file name in `sounds/ambience` without `.mp3`. Picked by name; the
/// game's own assignment isn't read.
#[derive(Resource)]
struct Loops(HashMap<String, String>);

impl Loops {
    fn load() -> Self {
        let loops: HashMap<String, String> =
            paths::read_json("ambience.json", include_bytes!("../../data/ambience.json"));
        let dir = paths::assets().join("sounds").join("ambience");
        for (segment, sound) in &loops {
            if !dir.join(format!("{sound}.mp3")).is_file() {
                error!("ambience.json: {segment}'s sound {sound} doesn't exist");
            }
        }
        Self(loops)
    }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(SoundBoxes::load())
        .insert_resource(Loops::load())
        .add_systems(
            Update,
            (start, fade)
                .chain()
                .run_if(not(resource_exists::<ScreenshotRequest>)),
        );
}

/// A playing loop.
#[derive(Component)]
struct Ambience {
    path: String,
    /// How far it has faded in, 0..1.
    level: f32,
}

/// The loop for where the camera is.
#[derive(SystemParam)]
struct Place<'w, 's> {
    camera: Single<'w, 's, &'static Transform, With<Camera3d>>,
    boxes: Res<'w, SoundBoxes>,
    current: Res<'w, CurrentZone>,
    segments: Res<'w, Segments>,
    loops: Res<'w, Loops>,
}

impl Place<'_, '_> {
    fn wanted(&self) -> Option<String> {
        let sound = match self.boxes.at(self.camera.translation) {
            Some(i) => &self.boxes.0[i].sound,
            None => self.loops.0.get(&self.segments.names[self.current.0?])?,
        };
        Some(format!("sounds/ambience/{sound}.mp3"))
    }
}

/// Starts the wanted loop, silent, unless it is playing already (or still fading out).
fn start(
    mut commands: Commands,
    place: Place,
    assets: Res<AssetServer>,
    playing: Query<&Ambience>,
) {
    let Some(path) = place.wanted() else {
        return;
    };
    if playing.iter().any(|a| a.path == path) {
        return;
    }
    commands.spawn((
        Ambience {
            path: path.clone(),
            level: 0.0,
        },
        AudioPlayer::<AudioSource>(assets.load(path)),
        PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0)),
    ));
}

/// Fades the wanted loop in and the others out, dropping those that are silent.
fn fade(
    mut commands: Commands,
    place: Place,
    settings: Res<AudioSettings>,
    time: Res<Time<Real>>,
    mode: Res<State<CamMode>>,
    mut playing: Query<(Entity, &mut Ambience, Option<&mut AudioSink>)>,
) {
    let wanted = place.wanted();
    let seconds = if *mode.get() == CamMode::Spawn {
        SPAWN_FADE
    } else {
        FADE
    };
    let step = time.delta_secs() / seconds;
    for (entity, mut ambience, sink) in &mut playing {
        let on = wanted.as_deref() == Some(ambience.path.as_str());
        // the sink appears once the file has loaded: fading in starts then
        let Some(mut sink) = sink else {
            if !on {
                commands.entity(entity).despawn();
            }
            continue;
        };
        ambience.level = (ambience.level + if on { step } else { -step }).clamp(0.0, 1.0);
        if !on && ambience.level == 0.0 {
            commands.entity(entity).despawn();
            continue;
        }
        // equal power, so a crossfade doesn't dip halfway
        let gain = (ambience.level * std::f32::consts::FRAC_PI_2).sin();
        sink.set_volume(Volume::Linear(
            gain * MAX_GAIN * settings.volume * settings.environment,
        ));
    }
}
