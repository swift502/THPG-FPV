//! The menu's settings. [`Setting::spec`] describes each one (its `config.ini` key, `THPG_*` override and
//! control); [`Settings`] reads and writes the resources behind them.
//!
//! They are saved to `config.ini` (`[settings]`, see `config`) and loaded at startup; a setting whose `THPG_*`
//! override is set keeps the override. Screenshot runs neither load nor save them. Timed benchmarks load but never save.

use bevy::{
    anti_alias::dlss::{DlssPerfQualityMode, DlssSuperResolutionSupported},
    ecs::system::SystemParam,
    prelude::*,
};

use crate::{
    fpv::audio::AudioSettings,
    fpv::drone::DroneSettings,
    fpv::video::VideoEffect,
    render::camera::{
        AntiAliasing, DEFAULT_EV, DEFAULT_MIN_EXPOSURE, DisplaySettings, ExposureCompensation,
        WindowChoice,
    },
    render::gi::{GI_RAYS, GiSettings, MAX_DENOISE_PASSES, MAX_EMISSIVE_STRENGTH},
    render::sky::SunAngles,
    render::water::WaterQuality,
    screenshot::ScreenshotRequest,
    ui::hud::HudSettings,
    world::Anisotropy,
};

/// Every value the menu edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Setting {
    WindowMode,
    FpsCap,
    Vsync,
    AntiAliasing,
    DlssMode,
    DlssSharpness,
    Anisotropy,
    ShadowCascades,
    Water,
    GiRays,
    GiDenoisePasses,
    EmissiveStrength,
    Exposure,
    MinExposure,
    MotionBlur,
    SunAzimuth,
    SunElevation,
    ShowFps,
    ShowBake,
    Volume,
    VideoEffect,
    WireCollision,
}

/// What a setting is.
pub(crate) struct Spec {
    /// Its key in `config.ini`.
    pub key: &'static str,
    /// The environment variable overriding it, which then wins over `config.ini`.
    pub env: Option<&'static str>,
    pub kind: Kind,
}

/// How a setting is edited, stored and shown.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// On or off, stored as true / false.
    Toggle,
    /// A number, snapped to `step` within `min..=max`, shown by `show`.
    Slider {
        min: f32,
        max: f32,
        step: f32,
        show: fn(f32) -> String,
    },
    /// One of these labels, stored by its label.
    Choice(&'static [&'static str]),
}

impl Setting {
    pub const ALL: [Setting; 22] = [
        Setting::WindowMode,
        Setting::FpsCap,
        Setting::Vsync,
        Setting::AntiAliasing,
        Setting::DlssMode,
        Setting::DlssSharpness,
        Setting::Anisotropy,
        Setting::ShadowCascades,
        Setting::Water,
        Setting::GiRays,
        Setting::GiDenoisePasses,
        Setting::EmissiveStrength,
        Setting::Exposure,
        Setting::MinExposure,
        Setting::MotionBlur,
        Setting::SunAzimuth,
        Setting::SunElevation,
        Setting::ShowFps,
        Setting::ShowBake,
        Setting::Volume,
        Setting::VideoEffect,
        Setting::WireCollision,
    ];

    pub fn spec(self) -> Spec {
        use Kind::{Choice, Toggle};
        let (key, env, kind) = match self {
            Setting::WindowMode => ("window_mode", None, Choice(&["Windowed", "Fullscreen"])),
            Setting::Vsync => ("vsync", None, Toggle),
            Setting::FpsCap => (
                "fps_cap",
                Some("THPG_FPS_CAP"),
                Choice(&["Off", "60", "120", "144", "165", "240"]),
            ),
            Setting::AntiAliasing => (
                "anti_aliasing",
                Some("THPG_AA"),
                Choice(&["Off", "FXAA", "SMAA", "DLSS"]),
            ),
            Setting::DlssMode => (
                "dlss_mode",
                Some("THPG_DLSS_MODE"),
                Choice(&[
                    "Ultra Performance",
                    "Performance",
                    "Balanced",
                    "Quality",
                    "DLAA",
                ]),
            ),
            Setting::DlssSharpness => ("dlss_sharpness", Some("THPG_DLSS_SHARPNESS"), PERCENT),
            Setting::Anisotropy => (
                "anisotropic_filtering",
                None,
                Choice(&["Off", "2x", "4x", "8x", "16x"]),
            ),
            Setting::ShadowCascades => (
                "shadow_quality",
                Some("THPG_CASCADES"),
                Choice(&["Off", "Low", "Medium", "High"]),
            ),
            Setting::Water => ("water_quality", None, Choice(&["Low", "High"])),
            Setting::GiRays => (
                "global_illumination",
                Some("THPG_NO_GI"),
                Choice(&["Off", "Low", "Medium", "High", "Ultra"]),
            ),
            Setting::GiDenoisePasses => (
                "gi_denoise_passes",
                None,
                slider(1.0, MAX_DENOISE_PASSES as f32, 1.0, |v| format!("{v:.0}")),
            ),
            Setting::EmissiveStrength => (
                "emissive_strength",
                None,
                slider(0.0, MAX_EMISSIVE_STRENGTH, 100.0, |v| format!("{v:.0}")),
            ),
            Setting::Exposure => ("exposure_offset", Some("THPG_EV"), EV),
            Setting::MinExposure => ("darkness_exposure_offset", None, EV),
            Setting::MotionBlur => ("motion_blur", None, PERCENT),
            Setting::SunAzimuth => (
                "sun_azimuth",
                Some("THPG_SUN"),
                slider(0.0, 360.0, 1.0, degrees),
            ),
            Setting::SunElevation => (
                "sun_elevation",
                Some("THPG_SUN"),
                slider(0.0, 180.0, 1.0, degrees),
            ),
            Setting::ShowFps => ("show_fps", None, Toggle),
            Setting::ShowBake => ("show_bake", None, Toggle),
            Setting::Volume => ("volume", None, PERCENT),
            Setting::VideoEffect => (
                "video_effect",
                None,
                Choice(&["Off", "TRYP Digital", "libfpv"]),
            ),
            Setting::WireCollision => ("wire_collision", None, Toggle),
        };
        Spec { key, env, kind }
    }

    /// Its choices' labels (none unless it is a [`Kind::Choice`]).
    pub fn options(self) -> &'static [&'static str] {
        match self.spec().kind {
            Kind::Choice(options) => options,
            _ => &[],
        }
    }
}

const fn slider(min: f32, max: f32, step: f32, show: fn(f32) -> String) -> Kind {
    Kind::Slider {
        min,
        max,
        step,
        show,
    }
}

/// A fraction from 0 to 1, shown in percent.
const PERCENT: Kind = slider(0.0, 1.0, 0.01, |v| format!("{:.0} %", v * 100.0));

fn degrees(v: f32) -> String {
    format!("{v:.0}°")
}

/// Both sliders show offsets from the camera defaults. Positive brightens.
const EV: Kind = slider(-3.0, 3.0, 0.1, |v| {
    if v == 0.0 {
        "0 EV".into()
    } else {
        format!("{v:+.1} EV")
    }
});

// The values behind the choices, in the order of their labels.
const WINDOW_MODES: [WindowChoice; 2] = [WindowChoice::Windowed, WindowChoice::Fullscreen];
const FPS_CAPS: [u32; 6] = [0, 60, 120, 144, 165, 240];
const ANTI_ALIASING: [AntiAliasing; 4] = [
    AntiAliasing::Off,
    AntiAliasing::Fxaa,
    AntiAliasing::Smaa,
    AntiAliasing::Dlss,
];
const DLSS_MODES: [DlssPerfQualityMode; 5] = [
    DlssPerfQualityMode::UltraPerformance,
    DlssPerfQualityMode::Performance,
    DlssPerfQualityMode::Balanced,
    DlssPerfQualityMode::Quality,
    DlssPerfQualityMode::Dlaa,
];
const ANISOTROPY: [u16; 5] = [1, 2, 4, 8, 16];
/// Off, then Low to High.
const SHADOW_CASCADES: [u32; 4] = [0, 2, 3, 4];
const WATER: [WaterQuality; 2] = [WaterQuality::Low, WaterQuality::High];
const VIDEO_EFFECTS: [VideoEffect; 3] = [VideoEffect::Off, VideoEffect::Tryp, VideoEffect::Libfpv];

/// `value`'s place in `values`, the first for a value not listed.
fn index<T: PartialEq>(values: &[T], value: &T) -> usize {
    values.iter().position(|v| v == value).unwrap_or(0)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Value {
    Bool(bool),
    Number(f32),
    Choice(usize),
}

impl Value {
    pub fn on(self) -> bool {
        self == Value::Bool(true)
    }

    pub fn number(self) -> f32 {
        match self {
            Value::Number(v) => v,
            _ => 0.0,
        }
    }

    pub fn choice(self) -> usize {
        match self {
            Value::Choice(i) => i,
            _ => 0,
        }
    }
}

/// The resources behind the settings.
#[derive(SystemParam)]
pub(crate) struct Settings<'w> {
    dlss: Option<Res<'w, DlssSuperResolutionSupported>>,
    display: ResMut<'w, DisplaySettings>,
    hud: ResMut<'w, HudSettings>,
    ev: ResMut<'w, ExposureCompensation>,
    sun: ResMut<'w, SunAngles>,
    gi: ResMut<'w, GiSettings>,
    audio: ResMut<'w, AudioSettings>,
    video: ResMut<'w, VideoEffect>,
    anisotropy: ResMut<'w, Anisotropy>,
    water: ResMut<'w, WaterQuality>,
    drone: ResMut<'w, DroneSettings>,
}

/// Writes through only on a change: a write flags the resource as changed, even an equal value.
macro_rules! put {
    ($place:expr, $value:expr) => {{
        let value = $value;
        if $place != value {
            $place = value;
        }
    }};
}

impl Settings<'_> {
    pub fn enabled(&self, s: Setting, i: usize) -> bool {
        s != Setting::AntiAliasing || ANTI_ALIASING[i] != AntiAliasing::Dlss || self.dlss.is_some()
    }

    pub fn using_dlss(&self) -> bool {
        self.display.anti_aliasing == AntiAliasing::Dlss
    }

    pub fn get(&self, s: Setting) -> Value {
        use Value::*;
        let display = &self.display;
        match s {
            Setting::WindowMode => Choice(index(&WINDOW_MODES, &display.window_mode)),
            Setting::Vsync => Bool(display.vsync),
            Setting::FpsCap => Choice(index(&FPS_CAPS, &display.fps_cap)),
            Setting::AntiAliasing => Choice(index(&ANTI_ALIASING, &display.anti_aliasing)),
            Setting::DlssMode => Choice(index(&DLSS_MODES, &display.dlss_mode)),
            Setting::DlssSharpness => Number(display.dlss_sharpness),
            Setting::Anisotropy => Choice(index(&ANISOTROPY, &self.anisotropy.0)),
            Setting::ShadowCascades => Choice(index(
                &SHADOW_CASCADES,
                &match display.shadow_cascades {
                    0 => 0,
                    n => n.clamp(2, 4),
                },
            )),
            Setting::Water => Choice(index(&WATER, &*self.water)),
            Setting::GiRays => Choice(match GI_RAYS.iter().position(|&r| r == self.gi.rays) {
                Some(i) if self.gi.enabled => i + 1,
                _ => 0,
            }),
            Setting::GiDenoisePasses => Number(self.gi.denoise_passes as f32),
            Setting::EmissiveStrength => Number(self.gi.emissive_strength),
            Setting::Exposure => Number(self.ev.0 - DEFAULT_EV),
            Setting::MinExposure => Number(DEFAULT_MIN_EXPOSURE - display.min_exposure),
            Setting::MotionBlur => Number(display.motion_blur),
            Setting::SunAzimuth => {
                let d = self.sun.azimuth.to_degrees();
                // 360 stays at the slider's end
                Number(if (0.0..=360.0).contains(&d) {
                    d
                } else {
                    d.rem_euclid(360.0)
                })
            }
            Setting::SunElevation => Number(self.sun.elevation.to_degrees()),
            Setting::ShowFps => Bool(self.hud.fps),
            Setting::ShowBake => Bool(self.hud.bake),
            Setting::Volume => Number(self.audio.volume),
            Setting::VideoEffect => Choice(index(&VIDEO_EFFECTS, &*self.video)),
            Setting::WireCollision => Bool(self.drone.wire_collision),
        }
    }

    /// Sets a value of the setting's kind; a slider's snaps to its step and range.
    pub fn set(&mut self, s: Setting, value: Value) {
        use Value::*;
        let value = match (s.spec().kind, value) {
            (Kind::Choice(_), Choice(i)) if !self.enabled(s, i) => return,
            (Kind::Slider { min, max, step, .. }, Number(v)) => {
                Number(((v / step).round() * step).clamp(min, max))
            }
            (_, value) => value,
        };
        let display = &mut self.display;
        match (s, value) {
            (Setting::WindowMode, Choice(i)) => put!(display.window_mode, WINDOW_MODES[i]),
            (Setting::Vsync, Bool(on)) => put!(display.vsync, on),
            (Setting::FpsCap, Choice(i)) => put!(display.fps_cap, FPS_CAPS[i]),
            (Setting::AntiAliasing, Choice(i)) => put!(display.anti_aliasing, ANTI_ALIASING[i]),
            (Setting::DlssMode, Choice(i)) => put!(display.dlss_mode, DLSS_MODES[i]),
            (Setting::DlssSharpness, Number(v)) => put!(display.dlss_sharpness, v),
            (Setting::Anisotropy, Choice(i)) => put!(self.anisotropy.0, ANISOTROPY[i]),
            (Setting::ShadowCascades, Choice(i)) => {
                put!(display.shadow_cascades, SHADOW_CASCADES[i])
            }
            (Setting::Water, Choice(i)) => put!(*self.water, WATER[i]),
            (Setting::GiRays, Choice(i)) => {
                put!(self.gi.enabled, i > 0);
                if i > 0 {
                    put!(self.gi.rays, GI_RAYS[i - 1]);
                }
            }
            (Setting::GiDenoisePasses, Number(v)) => put!(self.gi.denoise_passes, v as u32),
            (Setting::EmissiveStrength, Number(v)) => put!(self.gi.emissive_strength, v),
            (Setting::Exposure, Number(v)) => put!(self.ev.0, DEFAULT_EV + v),
            (Setting::MinExposure, Number(v)) => {
                put!(display.min_exposure, DEFAULT_MIN_EXPOSURE - v)
            }
            (Setting::MotionBlur, Number(v)) => put!(display.motion_blur, v),
            (Setting::SunAzimuth, Number(v)) => put!(self.sun.azimuth, v.to_radians()),
            (Setting::SunElevation, Number(v)) => put!(self.sun.elevation, v.to_radians()),
            (Setting::ShowFps, Bool(on)) => put!(self.hud.fps, on),
            (Setting::ShowBake, Bool(on)) => put!(self.hud.bake, on),
            (Setting::Volume, Number(v)) => put!(self.audio.volume, v),
            (Setting::VideoEffect, Choice(i)) => put!(*self.video, VIDEO_EFFECTS[i]),
            (Setting::WireCollision, Bool(on)) => put!(self.drone.wire_collision, on),
            _ => {}
        }
    }

    /// Puts the sun back at its default angles.
    pub fn reset_sun(&mut self) {
        put!(self.sun.azimuth, SunAngles::DEFAULT.azimuth);
        put!(self.sun.elevation, SunAngles::DEFAULT.elevation);
    }

    /// The value as shown next to its control (nothing for a toggle).
    pub fn shown(&self, s: Setting) -> String {
        match (s.spec().kind, self.get(s)) {
            (Kind::Slider { show, .. }, Value::Number(v)) => show(v),
            (Kind::Choice(options), Value::Choice(i)) => options[i].into(),
            _ => String::new(),
        }
    }

    /// The value as written in `config.ini`: a choice by its label, a number, or true / false.
    fn saved(&self, s: Setting) -> String {
        match self.get(s) {
            Value::Bool(on) => on.to_string(),
            Value::Number(v) if matches!(s, Setting::Exposure | Setting::MinExposure) => {
                format!("{v:.1}")
            }
            Value::Number(v) => v.to_string(),
            Value::Choice(i) => s.options()[i].into(),
        }
    }

    /// Sets a value read from `config.ini`; one that doesn't parse is ignored.
    fn load(&mut self, s: Setting, text: &str) {
        let value = match s.spec().kind {
            Kind::Toggle => text.parse().ok().map(Value::Bool),
            Kind::Slider { .. } => text
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .map(Value::Number),
            Kind::Choice(options) => options
                .iter()
                .position(|o| o.eq_ignore_ascii_case(text))
                .map(Value::Choice),
        };
        if let Some(value) = value {
            self.set(s, value);
        }
    }

    fn changed(&self) -> bool {
        self.display.is_changed()
            || self.hud.is_changed()
            || self.ev.is_changed()
            || self.sun.is_changed()
            || self.gi.is_changed()
            || self.audio.is_changed()
            || self.video.is_changed()
            || self.anisotropy.is_changed()
            || self.water.is_changed()
            || self.drone.is_changed()
    }
}

pub(crate) fn load_settings(mut settings: Settings, screenshot: Option<Res<ScreenshotRequest>>) {
    // AA overrides also work for report reproductions, which skip config.ini.
    for s in [
        Setting::AntiAliasing,
        Setting::DlssMode,
        Setting::DlssSharpness,
    ] {
        if let Some(text) = s.spec().env.and_then(|key| std::env::var(key).ok()) {
            settings.load(s, &text);
        }
    }
    if screenshot.is_some() {
        return;
    }
    let saved = crate::config::section("settings");
    for s in Setting::ALL {
        let spec = s.spec();
        if spec.env.is_some_and(|v| std::env::var_os(v).is_some()) {
            continue;
        }
        if let Some(text) = saved.get(spec.key) {
            settings.load(s, text);
        }
    }
}

/// Saves the settings half a second after a change (a dragged slider changes them every frame), and on exit.
pub(super) fn save_settings(
    settings: Settings,
    screenshot: Option<Res<ScreenshotRequest>>,
    benchmark: Option<Res<crate::ui::hud::Benchmark>>,
    time: Res<Time<Real>>,
    mut exit: MessageReader<AppExit>,
    mut dirty_since: Local<Option<f32>>,
) {
    if screenshot.is_some() || benchmark.is_some() {
        return;
    }
    let now = time.elapsed_secs();
    if settings.changed() && dirty_since.is_none() {
        *dirty_since = Some(now);
    }
    let exiting = exit.read().next().is_some();
    if dirty_since.is_some_and(|t| exiting || now - t >= 0.5) {
        *dirty_since = None;
        let entries: Vec<_> = Setting::ALL
            .iter()
            .map(|&s| (s.spec().key, settings.saved(s)))
            .collect();
        if let Err(e) = crate::config::set("settings", &entries) {
            warn!("saving the settings: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        UiFonts,
        menu::{controls, setup},
    };
    use bevy::ecs::system::RunSystemOnce;
    use bevy::ui::InteractionDisabled;

    fn dlss_row(world: &mut World) -> Display {
        world.run_system_once(controls::sync).unwrap();
        world
            .query::<(&controls::Part, &Node)>()
            .iter(world)
            .find(|(part, _)| matches!(part, controls::Part::DlssSettings))
            .unwrap()
            .1
            .display
    }

    fn menu_world() -> World {
        let mut world = World::new();
        world.init_resource::<DisplaySettings>();
        world.init_resource::<HudSettings>();
        world.init_resource::<ExposureCompensation>();
        world.insert_resource(SunAngles::DEFAULT);
        world.init_resource::<GiSettings>();
        world.init_resource::<AudioSettings>();
        world.init_resource::<VideoEffect>();
        world.init_resource::<Anisotropy>();
        world.init_resource::<WaterQuality>();
        world.init_resource::<DroneSettings>();
        world.insert_resource(UiFonts {
            regular: default(),
            semibold: default(),
            icons: default(),
        });
        world.run_system_once(setup).unwrap();
        world
    }

    #[test]
    fn lightmap_presets_round_trip() {
        let mut world = menu_world();
        world
            .run_system_once(|mut settings: Settings| {
                for (name, rays) in [
                    ("Low", 256),
                    ("Medium", 512),
                    ("High", 1024),
                    ("Ultra", 2048),
                ] {
                    settings.load(Setting::GiRays, name);
                    assert!(settings.gi.enabled);
                    assert_eq!(settings.gi.rays, rays);
                    assert_eq!(settings.saved(Setting::GiRays), name);
                }
                assert_eq!(settings.saved(Setting::GiDenoisePasses), "1");
                for (raw, expected) in [("0", "1"), ("2.8", "3"), ("6", "5")] {
                    settings.load(Setting::GiDenoisePasses, raw);
                    assert_eq!(settings.saved(Setting::GiDenoisePasses), expected);
                }
                settings.load(Setting::EmissiveStrength, "7500");
                assert_eq!(settings.saved(Setting::EmissiveStrength), "7500");
                settings.load(Setting::GiRays, "Off");
                assert!(!settings.gi.enabled);
                assert_eq!(settings.saved(Setting::GiRays), "Off");
            })
            .unwrap();
        world.run_system_once(controls::sync).unwrap();
    }

    #[test]
    fn dlss_requires_support_and_remembers_its_mode() {
        let mut world = menu_world();
        world.run_system_once(controls::disable_options).unwrap();
        assert_eq!(
            world
                .query_filtered::<&controls::DropdownOption, With<InteractionDisabled>>()
                .iter(&world)
                .count(),
            1
        );
        world
            .run_system_once(|mut settings: Settings| {
                settings.load(Setting::AntiAliasing, "DLSS");
                assert_eq!(settings.shown(Setting::AntiAliasing), "SMAA");
                assert!(!settings.using_dlss());
            })
            .unwrap();
        assert_eq!(dlss_row(&mut world), Display::None);
        world.insert_resource(DlssSuperResolutionSupported);
        world
            .run_system_once(|mut settings: Settings| {
                assert_eq!(settings.shown(Setting::AntiAliasing), "SMAA");
                assert!(!Setting::DlssMode.options().contains(&"Auto"));
                settings.load(Setting::DlssMode, "Auto");
                settings.load(Setting::AntiAliasing, "DLSS");
                assert!(settings.using_dlss());
                assert_eq!(settings.shown(Setting::DlssMode), "Balanced");
                assert_eq!(settings.shown(Setting::DlssSharpness), "50 %");
                settings.load(Setting::DlssSharpness, "0.75");
                assert_eq!(settings.shown(Setting::DlssSharpness), "75 %");
                settings.load(Setting::DlssMode, "performance");
                assert_eq!(settings.display.dlss_mode, DlssPerfQualityMode::Performance);
            })
            .unwrap();
        assert_eq!(dlss_row(&mut world), Display::Flex);
        world
            .run_system_once(|mut settings: Settings| {
                settings.load(Setting::AntiAliasing, "FXAA");
                assert!(!settings.using_dlss());
                assert_eq!(settings.saved(Setting::DlssMode), "Performance");
                assert_eq!(settings.saved(Setting::DlssSharpness), "0.75");
            })
            .unwrap();
        assert_eq!(dlss_row(&mut world), Display::None);
    }
}
