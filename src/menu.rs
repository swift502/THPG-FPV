//! Escape pause menu: a popup with General and Display
//! tabs. While it
//! is open, game time is paused and the other key bindings are off (see
//! [`controls_active`]). The drone's own settings are in libfpv's overlay (F8).
//!
//! The widgets are `bevy::ui_widgets` (headless: their state lives in the app's
//! resources); [`sync`] redraws them from those resources every frame the menu
//! is open, so keyboard shortcuts and the menu stay in step.
//!
//! The settings are saved to `config.ini` (`[settings]`, see `config`) and loaded at startup; a setting whose
//! `THPG_*` override is set keeps the override. Screenshot runs neither load nor save them.

use std::f32::consts::TAU;

use bevy::{
    ecs::system::SystemParam,
    input::{
        InputSystems,
        keyboard::KeyboardInput,
        mouse::{MouseScrollUnit, MouseWheel},
    },
    input_focus::{FocusedInput, InputFocus, InputFocusSystems, tab_navigation::TabIndex},
    picking::hover::Hovered,
    prelude::*,
    text::{EditableText, EditableTextFilter, FontSize, FontSource, FontWeight},
    ui::{Checked, InteractionDisabled},
    ui_widgets::{
        Activate, Button as WButton, Checkbox, SelectAllOnFocus, Slider, SliderRange, SliderStep,
        SliderThumb, SliderValue, TextInput, TrackClick, ValueChange,
    },
};

use crate::{
    camera::{AntiAliasing, DisplaySettings, ExposureCompensation, WindowChoice},
    gi::GiSettings,
    hud::HudSettings,
    sky::SunAngles,
    video::VideoEffect,
    world::{Anisotropy, DetailDistance},
};

pub fn plugin(app: &mut App) {
    app.init_state::<MenuState>()
        .init_resource::<MenuTab>()
        .add_systems(Startup, (setup, load_settings))
        .add_systems(Update, gi_progress)
        .add_systems(Last, save_settings)
        .add_systems(
            PreUpdate,
            toggle_menu
                .after(InputSystems)
                .after(crate::fpv::forward_input)
                .before(InputFocusSystems::Dispatch)
                .run_if(not_typing)
                .run_if(not_editing),
        )
        .add_systems(OnEnter(MenuState::Open), (open, show_overlay_key))
        .add_systems(OnExit(MenuState::Open), close)
        .add_systems(
            Update,
            (close_dropdowns, sync, hover, scroll)
                .chain()
                .run_if(in_state(MenuState::Open)),
        )
        .add_systems(Update, number_fields)
        .add_observer(on_toggle)
        .add_observer(on_slider)
        .add_observer(on_activate)
        .add_observer(on_field_key);
}

#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MenuState {
    #[default]
    Closed,
    Open,
}

/// Run condition for the app's key bindings: off while the menu is open, a report note is typed
/// or libfpv's overlay has the input.
pub fn controls_active(
    menu: Res<State<MenuState>>,
    typing: Typing,
    overlay: Res<crate::fpv::OverlayInput>,
) -> bool {
    *menu.get() == MenuState::Closed && !typing.active() && crate::fpv::overlay_released(overlay)
}

/// Whether a report note is being typed. Report mode is only in dev builds; otherwise this is always false.
#[derive(SystemParam)]
pub struct Typing<'w> {
    #[cfg(feature = "dev")]
    report: Res<'w, crate::report::ReportMode>,
    #[cfg(not(feature = "dev"))]
    _none: std::marker::PhantomData<&'w ()>,
}

impl Typing<'_> {
    pub fn active(&self) -> bool {
        #[cfg(feature = "dev")]
        {
            self.report.typing()
        }
        #[cfg(not(feature = "dev"))]
        {
            false
        }
    }
}

/// Run condition: no report note is being typed.
pub fn not_typing(typing: Typing) -> bool {
    !typing.active()
}

// Colours of the GitHub Copilot app's dark theme.
pub(crate) const PANEL: Color = Color::srgb_u8(0x1e, 0x17, 0x14);
pub(crate) const PANEL_BORDER: Color = Color::srgb_u8(0x39, 0x31, 0x2c);
pub(crate) const DIVIDER: Color = Color::srgb_u8(0x2e, 0x27, 0x22);
pub(crate) const SELECTED: Color = Color::srgb_u8(0x28, 0x22, 0x1d);
pub(crate) const CARD: Color = Color::srgb_u8(0x25, 0x1e, 0x1a);
pub(crate) const TEXT: Color = Color::srgb_u8(0xd4, 0xc4, 0xb0);
pub(crate) const MUTED: Color = Color::srgb_u8(0x9b, 0x97, 0x80);
pub(crate) const CONTROL_BORDER: Color = Color::srgb_u8(0x48, 0x3f, 0x38);
pub(crate) const TOGGLE_ON: Color = Color::srgb_u8(0x89, 0xa0, 0xd2);
pub(crate) const ACCENT: Color = Color::srgb_u8(0x86, 0xb1, 0xd0);
pub(crate) const TRACK: Color = Color::srgb_u8(0x35, 0x2d, 0x28);
pub(crate) const CONTROL: Color = Color::srgb_u8(0x23, 0x1c, 0x1a);
pub(crate) const BUTTON_BORDER: Color = Color::srgb_u8(0x3c, 0x34, 0x2f);
pub(crate) const BUTTON_HOVER: Color = Color::srgb_u8(0x2d, 0x26, 0x22);

// Segoe MDL2 Assets glyphs.
const ICON_GENERAL: &str = "\u{E713}";
const ICON_DISPLAY: &str = "\u{E7F4}";
const ICON_SHORTCUTS: &str = "\u{E765}";
pub(crate) const ICON_QUIT: &str = "\u{E7E8}";
const ICON_CLOSE: &str = "\u{E711}";
const ICON_CHEVRON: &str = "\u{E70D}";

/// Vertical padding of a setting row, and the space above a section heading.
pub(crate) const ROW_PAD: f32 = 5.0;
pub(crate) const HEADING_GAP: f32 = 20.0;
const TOGGLE_W: f32 = 40.0;
const TOGGLE_H: f32 = 20.0;
const KNOB: f32 = 14.0;
pub(crate) const SLIDER_W: f32 = 200.0;
const THUMB: f32 = 14.0;
const DROPDOWN_W: f32 = 180.0;
#[allow(dead_code)] // no setting uses it at the moment
const NUMBER_W: f32 = 90.0;

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
enum MenuTab {
    #[default]
    General,
    Display,
    Shortcuts,
}

impl MenuTab {
    const ALL: [MenuTab; 3] = [MenuTab::General, MenuTab::Display, MenuTab::Shortcuts];

    fn label(self) -> &'static str {
        match self {
            MenuTab::General => "General",
            MenuTab::Display => "Display",
            MenuTab::Shortcuts => "Shortcuts",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            MenuTab::General => ICON_GENERAL,
            MenuTab::Display => ICON_DISPLAY,
            MenuTab::Shortcuts => ICON_SHORTCUTS,
        }
    }
}

/// Every value the menu edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Setting {
    WindowMode,
    Vsync,
    FpsCap,
    AntiAliasing,
    Anisotropy,
    ShadowCascades,
    DrawDistance,
    GiRays,
    Exposure,
    Bloom,
    MotionBlur,
    SunAzimuth,
    SunElevation,
    ShowFps,
    ShowBake,
    Volume,
    VideoEffect,
}

const WINDOW_MODES: [WindowChoice; 3] = [
    WindowChoice::Windowed,
    WindowChoice::Borderless,
    WindowChoice::Fullscreen,
];
const FPS_CAPS: [u32; 6] = [0, 60, 120, 144, 165, 240];
const ANTI_ALIASING: [AntiAliasing; 3] =
    [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Smaa];
const ANISOTROPY: [u16; 5] = [1, 2, 4, 8, 16];
const GI_RAYS: [u32; 4] = [32, 64, 128, 256];
const VIDEO_EFFECTS: [VideoEffect; 3] = [VideoEffect::Off, VideoEffect::Tryp, VideoEffect::Libfpv];

impl Setting {
    const ALL: [Setting; 17] = [
        Setting::WindowMode,
        Setting::Vsync,
        Setting::FpsCap,
        Setting::AntiAliasing,
        Setting::Anisotropy,
        Setting::ShadowCascades,
        Setting::DrawDistance,
        Setting::GiRays,
        Setting::Exposure,
        Setting::Bloom,
        Setting::MotionBlur,
        Setting::SunAzimuth,
        Setting::SunElevation,
        Setting::ShowFps,
        Setting::ShowBake,
        Setting::Volume,
        Setting::VideoEffect,
    ];

    /// Its key in `config.ini`.
    fn key(self) -> &'static str {
        match self {
            Setting::WindowMode => "window_mode",
            Setting::Vsync => "vsync",
            Setting::FpsCap => "fps_cap",
            Setting::AntiAliasing => "anti_aliasing",
            Setting::Anisotropy => "anisotropic_filtering",
            Setting::ShadowCascades => "shadow_quality",
            Setting::DrawDistance => "draw_distance",
            Setting::GiRays => "global_illumination",
            Setting::Exposure => "exposure",
            Setting::Bloom => "bloom",
            Setting::MotionBlur => "motion_blur",
            Setting::SunAzimuth => "sun_azimuth",
            Setting::SunElevation => "sun_elevation",
            Setting::ShowFps => "show_fps",
            Setting::ShowBake => "show_bake",
            Setting::Volume => "volume",
            Setting::VideoEffect => "video_effect",
        }
    }

    /// The environment variable overriding it, which then wins over `config.ini`.
    fn env(self) -> Option<&'static str> {
        match self {
            Setting::FpsCap => Some("THPG_FPS_CAP"),
            Setting::ShadowCascades => Some("THPG_CASCADES"),
            Setting::DrawDistance => Some("THPG_DETAIL"),
            Setting::GiRays => Some("THPG_NO_GI"),
            Setting::Exposure => Some("THPG_EV"),
            Setting::SunAzimuth | Setting::SunElevation => Some("THPG_SUN"),
            _ => None,
        }
    }

    fn is_bool(self) -> bool {
        matches!(
            self,
            Setting::Vsync | Setting::Bloom | Setting::ShowFps | Setting::ShowBake
        )
    }

    /// Slider minimum, maximum and step.
    fn range(self) -> (f32, f32, f32) {
        match self {
            Setting::Exposure => (-8.0, 8.0, 0.5),
            Setting::DrawDistance => (0.0, 500.0, 10.0),
            Setting::SunAzimuth => (0.0, 359.0, 1.0),
            Setting::SunElevation => (-11.0, 89.0, 1.0),
            _ => (0.0, 1.0, 0.01),
        }
    }

    fn options(self) -> &'static [&'static str] {
        match self {
            Setting::WindowMode => &["Windowed", "Windowed borderless", "Fullscreen"],
            Setting::FpsCap => &["Off", "60", "120", "144", "165", "240"],
            Setting::AntiAliasing => &["Off", "FXAA", "SMAA"],
            Setting::Anisotropy => &["Off", "2x", "4x", "8x", "16x"],
            Setting::ShadowCascades => &["Low", "Medium", "High"],
            Setting::GiRays => &["Off", "Low", "Medium", "High", "Ultra"],
            Setting::VideoEffect => &["Off", "TRYP Digital", "libfpv"],
            _ => &[],
        }
    }
}

/// The resources behind the settings, read and written by [`Setting`].
#[derive(SystemParam)]
pub(crate) struct Settings<'w> {
    display: ResMut<'w, DisplaySettings>,
    hud: ResMut<'w, HudSettings>,
    ev: ResMut<'w, ExposureCompensation>,
    sun: ResMut<'w, SunAngles>,
    gi: ResMut<'w, GiSettings>,
    audio: ResMut<'w, crate::audio::AudioSettings>,
    video: ResMut<'w, VideoEffect>,
    detail: ResMut<'w, DetailDistance>,
    anisotropy: ResMut<'w, Anisotropy>,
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
    fn enabled(&self, _s: Setting) -> bool {
        true
    }

    fn get_bool(&self, s: Setting) -> bool {
        match s {
            Setting::Vsync => self.display.vsync,
            Setting::Bloom => self.display.bloom,
            Setting::ShowFps => self.hud.fps,
            Setting::ShowBake => self.hud.bake,
            _ => false,
        }
    }

    fn set_bool(&mut self, s: Setting, v: bool) {
        match s {
            Setting::Vsync => put!(self.display.vsync, v),
            Setting::Bloom => put!(self.display.bloom, v),
            Setting::ShowFps => put!(self.hud.fps, v),
            Setting::ShowBake => put!(self.hud.bake, v),
            _ => {}
        }
    }

    fn get_f32(&self, s: Setting) -> f32 {
        match s {
            Setting::Exposure => self.ev.0,
            Setting::DrawDistance => self.detail.0,
            Setting::SunAzimuth => self.sun.azimuth.rem_euclid(TAU).to_degrees(),
            Setting::SunElevation => self.sun.elevation.to_degrees(),
            Setting::Volume => self.audio.volume,
            Setting::MotionBlur => self.display.motion_blur,
            _ => 0.0,
        }
    }

    fn set_f32(&mut self, s: Setting, v: f32) {
        let (min, max, step) = s.range();
        let v = ((v / step).round() * step).clamp(min, max);
        match s {
            Setting::Exposure => put!(self.ev.0, v),
            Setting::DrawDistance => put!(self.detail.0, v),
            Setting::SunAzimuth => put!(self.sun.azimuth, v.to_radians()),
            Setting::SunElevation => put!(self.sun.elevation, v.to_radians()),
            Setting::Volume => put!(self.audio.volume, v),
            Setting::MotionBlur => put!(self.display.motion_blur, v),
            _ => {}
        }
    }

    fn get_choice(&self, s: Setting) -> usize {
        match s {
            Setting::WindowMode => WINDOW_MODES
                .iter()
                .position(|&m| m == self.display.window_mode)
                .unwrap_or(0),
            Setting::FpsCap => FPS_CAPS
                .iter()
                .position(|&c| c == self.display.fps_cap)
                .unwrap_or(0),
            Setting::AntiAliasing => ANTI_ALIASING
                .iter()
                .position(|&m| m == self.display.anti_aliasing)
                .unwrap_or(0),
            Setting::Anisotropy => ANISOTROPY
                .iter()
                .position(|&a| a == self.anisotropy.0)
                .unwrap_or(0),
            Setting::ShadowCascades => self.display.shadow_cascades.clamp(2, 4) as usize - 2,
            Setting::GiRays if !self.gi.enabled => 0,
            Setting::GiRays => GI_RAYS
                .iter()
                .position(|&r| r == self.gi.rays)
                .map_or(0, |i| i + 1),
            Setting::VideoEffect => VIDEO_EFFECTS
                .iter()
                .position(|&e| e == *self.video)
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn set_choice(&mut self, s: Setting, i: usize) {
        match s {
            Setting::WindowMode => put!(self.display.window_mode, WINDOW_MODES[i]),
            Setting::FpsCap => put!(self.display.fps_cap, FPS_CAPS[i]),
            Setting::AntiAliasing => put!(self.display.anti_aliasing, ANTI_ALIASING[i]),
            Setting::Anisotropy => put!(self.anisotropy.0, ANISOTROPY[i]),
            Setting::ShadowCascades => put!(self.display.shadow_cascades, i as u32 + 2),
            Setting::VideoEffect => put!(*self.video, VIDEO_EFFECTS[i]),
            Setting::GiRays => {
                put!(self.gi.enabled, i > 0);
                if i > 0 {
                    put!(self.gi.rays, GI_RAYS[i - 1]);
                }
            }
            _ => {}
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
            || self.detail.is_changed()
            || self.anisotropy.is_changed()
    }

    /// The value as written in `config.ini`: a choice by its label, a number, or true / false.
    fn save(&self, s: Setting) -> String {
        if !s.options().is_empty() {
            s.options()[self.get_choice(s)].into()
        } else if s.is_bool() {
            self.get_bool(s).to_string()
        } else {
            self.get_f32(s).to_string()
        }
    }

    /// Sets a value read from `config.ini`; one that doesn't parse is ignored.
    fn load(&mut self, s: Setting, value: &str) {
        if !s.options().is_empty() {
            if let Some(i) = s
                .options()
                .iter()
                .position(|o| o.eq_ignore_ascii_case(value))
            {
                self.set_choice(s, i);
            }
        } else if s.is_bool() {
            if let Ok(v) = value.parse() {
                self.set_bool(s, v);
            }
        } else if let Ok(v) = value.parse() {
            self.set_f32(s, v);
        }
    }

    /// The value as shown next to its control.
    fn format(&self, s: Setting) -> String {
        let v = self.get_f32(s);
        match s {
            Setting::SunAzimuth | Setting::SunElevation => {
                format!("{v:.0}°")
            }
            Setting::Exposure => format!("{v:+.1} EV"),
            Setting::DrawDistance => format!("{v:.0} m"),
            Setting::Volume | Setting::MotionBlur => format!("{:.0} %", v * 100.0),
            Setting::WindowMode
            | Setting::FpsCap
            | Setting::AntiAliasing
            | Setting::Anisotropy
            | Setting::ShadowCascades
            | Setting::GiRays
            | Setting::VideoEffect => s.options()[self.get_choice(s)].into(),
            _ => String::new(),
        }
    }
}

pub(crate) fn load_settings(
    mut settings: Settings,
    screenshot: Option<Res<crate::screenshot::ScreenshotRequest>>,
) {
    if screenshot.is_some() {
        return;
    }
    let saved = crate::config::section("settings");
    for s in Setting::ALL {
        if s.env().is_some_and(|v| std::env::var_os(v).is_some()) {
            continue;
        }
        if let Some(value) = saved.get(s.key()) {
            settings.load(s, value);
        }
    }
}

/// Saves the settings half a second after a change (a dragged slider changes them every frame), and on exit.
fn save_settings(
    settings: Settings,
    screenshot: Option<Res<crate::screenshot::ScreenshotRequest>>,
    time: Res<Time<Real>>,
    mut exit: MessageReader<AppExit>,
    mut dirty_since: Local<Option<f32>>,
) {
    if screenshot.is_some() {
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
            .map(|&s| (s.key(), settings.save(s)))
            .collect();
        if let Err(e) = crate::config::set("settings", &entries) {
            warn!("saving the settings: {e}");
        }
    }
}

#[derive(Resource)]
pub(crate) struct UiFonts {
    pub regular: Handle<Font>,
    pub semibold: Handle<Font>,
    pub icons: Handle<Font>,
}

impl UiFonts {
    pub(crate) fn load(fonts: &mut Assets<Font>) -> Self {
        let mut load = |file: &str| {
            std::fs::read(format!("C:/Windows/Fonts/{file}"))
                .map(|bytes| fonts.add(Font::from_bytes(bytes)))
                .unwrap_or_default()
        };
        Self {
            regular: load("segoeui.ttf"),
            semibold: load("seguisb.ttf"),
            icons: load("segmdl2.ttf"),
        }
    }
}

pub(crate) fn text(
    content: impl Into<String>,
    font: &Handle<Font>,
    size: f32,
    color: Color,
) -> impl Bundle {
    (
        Text::new(content),
        TextFont {
            font: FontSource::Handle(font.clone()),
            font_size: FontSize::Px(size),
            weight: FontWeight::NORMAL,
            ..default()
        },
        TextColor(color),
    )
}

#[derive(Component)]
struct MenuRoot;

#[derive(Component)]
struct NumberField {
    setting: Setting,
    /// Focused since the value was last applied.
    editing: bool,
}

#[derive(Component)]
struct TabButton(MenuTab);

#[derive(Component)]
struct Page(MenuTab);

/// A page's scrolling settings list.
#[derive(Component)]
struct PageBody;

/// A widget bound to a setting.
#[derive(Component)]
struct Control(Setting);

/// Text showing a setting's value.
#[derive(Component)]
struct ValueLabel(Setting);

#[derive(Component)]
struct ToggleKnob;

#[derive(Component)]
struct SliderFill;

/// A dropdown: its head and its list of options, open or not.
#[derive(Component)]
struct Dropdown;

#[derive(Component)]
struct DropdownList;

#[derive(Component)]
struct DropdownOption(Setting, usize);

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Action {
    Resume,
    Quit,
    /// Closes the menu and opens libfpv's overlay.
    OpenOverlay,
    /// Puts the sun back at its default angles.
    ResetSun,
}

/// Buttons that light up under the pointer.
#[derive(Component)]
pub(crate) struct HoverBg {
    pub normal: Color,
    pub hover: Color,
}

fn setup(mut commands: Commands, mut fonts: ResMut<Assets<Font>>) {
    let f = UiFonts::load(&mut fonts);
    commands
        .spawn((
            MenuRoot,
            Node {
                position_type: PositionType::Absolute,
                width: percent(100.0),
                height: percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.5)),
            GlobalZIndex(50),
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    width: px(860.0),
                    height: px(680.0),
                    max_height: percent(95.0),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(8.0)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_BORDER),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.6),
                    px(0.0),
                    px(8.0),
                    px(0.0),
                    px(32.0),
                ),
            ))
            .with_children(|panel| {
                sidebar(panel, &f);
                panel
                    .spawn(Node {
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Column,
                        ..default()
                    })
                    .with_children(|content| {
                        general_page(content, &f);
                        display_page(content, &f);
                        shortcuts_page(content, &f);
                    });
            });
        });
    spawn_gi_progress(&mut commands, &f);
    commands.insert_resource(f);
}

#[derive(Component)]
struct GiBar;

#[derive(Component)]
struct GiBarFill;

#[derive(Component)]
struct GiBarText;

/// Bottom centre while the lighting bakes: a label and a bar on a translucent black box, like the FPS readout.
fn spawn_gi_progress(commands: &mut Commands, f: &UiFonts) {
    commands.spawn((
        GiBar,
        Visibility::Hidden,
        Pickable::IGNORE,
        Node {
            position_type: PositionType::Absolute,
            bottom: px(24.0),
            width: percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        },
        children![(
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(8.0),
                padding: UiRect::axes(px(12.0), px(8.0)),
                border_radius: BorderRadius::all(px(4.0)),
                ..default()
            },
            crate::hud::hud_box(),
            children![
                (GiBarText, text("", &f.regular, 13.0, Color::WHITE)),
                (
                    Node {
                        width: px(SLIDER_W),
                        height: px(4.0),
                        border_radius: BorderRadius::all(px(2.0)),
                        ..default()
                    },
                    BackgroundColor(TRACK),
                    children![(
                        GiBarFill,
                        Node {
                            width: percent(0.0),
                            height: percent(100.0),
                            border_radius: BorderRadius::all(px(2.0)),
                            ..default()
                        },
                        BackgroundColor(ACCENT),
                    )],
                ),
            ],
        )],
    ));
}

fn gi_progress(
    progress: Res<crate::gi::GiProgress>,
    hud: Res<HudSettings>,
    mut bar: Single<&mut Visibility, With<GiBar>>,
    mut fill: Single<&mut Node, With<GiBarFill>>,
    mut label: Single<&mut Text, With<GiBarText>>,
) {
    if !progress.is_changed() && !hud.is_changed() {
        return;
    }
    let Some(p) = progress.0.filter(|_| hud.bake) else {
        **bar = Visibility::Hidden;
        return;
    };
    **bar = Visibility::Inherited;
    fill.width = percent(p * 100.0);
    label.0 = format!("Baking lighting  {:.0}%", p * 100.0);
}

fn sidebar(panel: &mut ChildSpawnerCommands, f: &UiFonts) {
    panel
        .spawn((
            Node {
                width: px(220.0),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(px(10.0)),
                row_gap: px(2.0),
                border: UiRect::right(px(1.0)),
                ..default()
            },
            BorderColor::all(DIVIDER),
        ))
        .with_children(|side| {
            side.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::axes(px(12.0), px(10.0)),
                    margin: UiRect::bottom(px(10.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(CARD),
            ))
            .with_children(|card| {
                card.spawn(text("THPG FPV", &f.semibold, 14.0, TEXT));
                card.spawn(text("Paused", &f.regular, 12.0, MUTED));
            });
            for tab in MenuTab::ALL {
                side.spawn((
                    WButton,
                    TabButton(tab),
                    Hovered::default(),
                    nav_item(),
                    BackgroundColor(Color::NONE),
                ))
                .with_children(|b| {
                    b.spawn(text(tab.icon(), &f.icons, 14.0, TEXT));
                    b.spawn(text(tab.label(), &f.regular, 14.0, TEXT));
                });
            }
            side.spawn(Node {
                flex_grow: 1.0,
                ..default()
            });
            side.spawn((
                WButton,
                Action::Quit,
                Hovered::default(),
                HoverBg {
                    normal: Color::NONE,
                    hover: SELECTED,
                },
                nav_item(),
                BackgroundColor(Color::NONE),
            ))
            .with_children(|b| {
                b.spawn(text(ICON_QUIT, &f.icons, 14.0, TEXT));
                b.spawn(text("Quit", &f.regular, 14.0, TEXT));
            });
        });
}

fn nav_item() -> Node {
    Node {
        align_items: AlignItems::Center,
        column_gap: px(12.0),
        padding: UiRect::axes(px(12.0), px(8.0)),
        border_radius: BorderRadius::all(px(6.0)),
        ..default()
    }
}

/// A tab's content: its title with the close button, then the rows `build` adds.
fn page(
    content: &mut ChildSpawnerCommands,
    f: &UiFonts,
    tab: MenuTab,
    build: impl FnOnce(&mut ChildSpawnerCommands),
) {
    content
        .spawn((
            Page(tab),
            Node {
                flex_grow: 1.0,
                min_height: px(0.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::new(px(28.0), px(20.0), px(18.0), px(18.0)),
                ..default()
            },
        ))
        .with_children(|page| {
            page.spawn(Node {
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                margin: UiRect::bottom(px(4.0)),
                ..default()
            })
            .with_children(|title| {
                title.spawn(text(tab.label(), &f.semibold, 20.0, TEXT));
                title
                    .spawn((
                        WButton,
                        Action::Resume,
                        Hovered::default(),
                        HoverBg {
                            normal: Color::NONE,
                            hover: SELECTED,
                        },
                        Node {
                            width: px(28.0),
                            height: px(28.0),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            border_radius: BorderRadius::all(px(6.0)),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                    ))
                    .with_children(|b| {
                        b.spawn(text(ICON_CLOSE, &f.icons, 12.0, TEXT));
                    });
            });
            // the settings scroll (mouse wheel) when they don't fit
            page.spawn((
                PageBody,
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0.0),
                    min_height: px(0.0),
                    flex_direction: FlexDirection::Column,
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
            ))
            .with_children(build);
        });
}

/// Scrolls the open page's settings.
fn scroll(
    mut wheel: MessageReader<MouseWheel>,
    mut bodies: Query<(&mut ScrollPosition, &ComputedNode), With<PageBody>>,
) {
    let dy: f32 = wheel
        .read()
        .map(|w| match w.unit {
            MouseScrollUnit::Line => w.y * 40.0,
            MouseScrollUnit::Pixel => w.y,
        })
        .sum();
    if dy == 0.0 {
        return;
    }
    for (mut position, node) in &mut bodies {
        let max = ((node.content_size.y - node.size.y) * node.inverse_scale_factor).max(0.0);
        position.y = (position.y - dy).clamp(0.0, max);
    }
}

fn heading(page: &mut ChildSpawnerCommands, f: &UiFonts, label: &str, value: Option<Setting>) {
    page.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::FlexEnd,
        margin: UiRect::new(px(0.0), px(0.0), px(HEADING_GAP), px(4.0)),
        ..default()
    })
    .with_children(|h| {
        h.spawn(text(label, &f.semibold, 13.0, MUTED));
        if let Some(s) = value {
            h.spawn((ValueLabel(s), text("", &f.regular, 12.0, MUTED)));
        }
    });
}

/// A row: label on the left, `control` on the right.
pub(crate) fn row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    label: &str,
    control: impl FnOnce(&mut ChildSpawnerCommands),
) {
    page.spawn((Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        column_gap: px(16.0),
        padding: UiRect::vertical(px(ROW_PAD)),
        ..default()
    },))
        .with_children(|r| {
            r.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_shrink: 1.0,
                ..default()
            })
            .with_children(|l| {
                l.spawn(text(label, &f.semibold, 14.0, TEXT));
            });
            r.spawn(Node {
                align_items: AlignItems::Center,
                column_gap: px(12.0),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(control);
        });
}

fn toggle(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    row(page, f, label, |c| {
        c.spawn((
            Checkbox,
            Control(s),
            Hovered::default(),
            Node {
                width: px(TOGGLE_W),
                height: px(TOGGLE_H),
                border_radius: BorderRadius::all(px(TOGGLE_H / 2.0)),
                ..default()
            },
            BackgroundColor(CONTROL_BORDER),
        ))
        .with_children(|t| {
            t.spawn((
                ToggleKnob,
                Node {
                    position_type: PositionType::Absolute,
                    top: px((TOGGLE_H - KNOB) / 2.0),
                    left: px((TOGGLE_H - KNOB) / 2.0),
                    width: px(KNOB),
                    height: px(KNOB),
                    border_radius: BorderRadius::all(px(KNOB / 2.0)),
                    ..default()
                },
                BackgroundColor(TEXT),
            ));
        });
    });
}

fn slider(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    let (min, max, step) = s.range();
    row(page, f, label, |c| {
        c.spawn((
            ValueLabel(s),
            text("", &f.regular, 13.0, TEXT),
            Node {
                min_width: px(110.0),
                justify_content: JustifyContent::FlexEnd,
                ..default()
            },
            TextLayout::justify(Justify::Right),
        ));
        c.spawn((
            Slider {
                track_click: TrackClick::Snap,
                ..default()
            },
            Control(s),
            SliderRange::new(min, max),
            SliderStep(step),
            SliderValue(min),
            Hovered::default(),
            Node {
                width: px(SLIDER_W),
                height: px(20.0),
                ..default()
            },
        ))
        .with_children(|sl| {
            let bar = |left, width: Val| Node {
                position_type: PositionType::Absolute,
                top: px(8.0),
                left,
                width,
                height: px(4.0),
                border_radius: BorderRadius::all(px(2.0)),
                ..default()
            };
            sl.spawn((bar(px(0.0), percent(100.0)), BackgroundColor(TRACK)));
            sl.spawn((SliderFill, bar(px(0.0), px(0.0)), BackgroundColor(ACCENT)));
            sl.spawn((
                SliderThumb,
                Node {
                    position_type: PositionType::Absolute,
                    top: px((20.0 - THUMB) / 2.0),
                    left: px(0.0),
                    width: px(THUMB),
                    height: px(THUMB),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(THUMB / 2.0)),
                    ..default()
                },
                BackgroundColor(CONTROL),
                BorderColor::all(CONTROL_BORDER),
            ));
        });
    });
}

#[allow(dead_code)] // no setting uses it at the moment
/// A text field for typed values: Enter or clicking away applies, Escape reverts.
fn number(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    row(page, f, label, |c| {
        c.spawn((
            Node {
                width: px(NUMBER_W),
                height: px(30.0),
                align_items: AlignItems::Center,
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(6.0)),
                ..default()
            },
            BackgroundColor(CONTROL),
            BorderColor::all(CONTROL_BORDER),
        ))
        .with_children(|b| {
            b.spawn((
                TextInput,
                // pointer presses only focus entities with a tab index
                TabIndex(0),
                NumberField {
                    setting: s,
                    editing: false,
                },
                SelectAllOnFocus,
                EditableText {
                    max_characters: Some(8),
                    ..default()
                },
                EditableTextFilter::new(|c| c.is_ascii_digit() || c == '.'),
                TextFont {
                    font: FontSource::Handle(f.regular.clone()),
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(TEXT),
                Node {
                    width: percent(100.0),
                    padding: UiRect::horizontal(px(10.0)),
                    ..default()
                },
            ));
        });
    });
}

fn dropdown(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    row(page, f, label, |c| {
        c.spawn((
            Dropdown,
            Hovered::default(),
            Node {
                width: px(DROPDOWN_W),
                ..default()
            },
        ))
        .with_children(|d| {
            d.spawn((
                WButton,
                Control(s),
                Hovered::default(),
                HoverBg {
                    normal: CONTROL,
                    hover: BUTTON_HOVER,
                },
                Node {
                    width: percent(100.0),
                    height: px(32.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::horizontal(px(12.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(CONTROL),
                BorderColor::all(CONTROL_BORDER),
            ))
            .with_children(|h| {
                h.spawn((ValueLabel(s), text("", &f.regular, 13.0, TEXT)));
                h.spawn(text(ICON_CHEVRON, &f.icons, 10.0, MUTED));
            });
            d.spawn((
                DropdownList,
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    top: px(36.0),
                    left: px(0.0),
                    width: percent(100.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(px(4.0)),
                    border: UiRect::all(px(1.0)),
                    border_radius: BorderRadius::all(px(6.0)),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(PANEL_BORDER),
                BoxShadow::new(
                    Color::srgba(0.0, 0.0, 0.0, 0.5),
                    px(0.0),
                    px(4.0),
                    px(0.0),
                    px(12.0),
                ),
                GlobalZIndex(100),
            ))
            .with_children(|list| {
                for (i, option) in s.options().iter().enumerate() {
                    list.spawn((
                        WButton,
                        DropdownOption(s, i),
                        Hovered::default(),
                        HoverBg {
                            normal: Color::NONE,
                            hover: SELECTED,
                        },
                        Node {
                            padding: UiRect::axes(px(10.0), px(6.0)),
                            border_radius: BorderRadius::all(px(4.0)),
                            ..default()
                        },
                        BackgroundColor(Color::NONE),
                    ))
                    .with_children(|o| {
                        o.spawn(text(*option, &f.regular, 13.0, TEXT));
                    });
                }
            });
        });
    });
}

fn button_row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    action: Action,
    label: &str,
    caption: &str,
) {
    page.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        padding: UiRect::vertical(px(ROW_PAD)),
        ..default()
    })
    .with_children(|r| {
        let mut l = r.spawn(text(label, &f.semibold, 14.0, TEXT));
        if action == Action::OpenOverlay {
            l.insert(OverlayKeyLabel(label.into()));
        }
        r.spawn((
            WButton,
            action,
            Hovered::default(),
            HoverBg {
                normal: CONTROL,
                hover: BUTTON_HOVER,
            },
            Node {
                padding: UiRect::axes(px(14.0), px(6.0)),
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(6.0)),
                ..default()
            },
            BackgroundColor(CONTROL),
            BorderColor::all(BUTTON_BORDER),
        ))
        .with_children(|b| {
            b.spawn(text(caption, &f.regular, 13.0, TEXT));
        });
    });
}

fn display_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::Display, |p| {
        heading(p, f, "Window", None);
        dropdown(p, f, Setting::WindowMode, "Window mode");
        dropdown(p, f, Setting::FpsCap, "Frame rate cap");
        toggle(p, f, Setting::Vsync, "V-sync");
        heading(p, f, "Image", None);
        slider(p, f, Setting::Exposure, "Exposure");
        toggle(p, f, Setting::Bloom, "Bloom");
        slider(p, f, Setting::MotionBlur, "Motion blur");
        dropdown(p, f, Setting::VideoEffect, "Video effect");
        heading(p, f, "Graphics", None);
        dropdown(p, f, Setting::ShadowCascades, "Shadows");
        dropdown(p, f, Setting::GiRays, "Global illumination");
        dropdown(p, f, Setting::AntiAliasing, "Anti-aliasing");
        dropdown(p, f, Setting::Anisotropy, "Anisotropic filtering");
        slider(p, f, Setting::DrawDistance, "Draw distance");
    });
}

fn general_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::General, |p| {
        heading(p, f, "Drone", None);
        button_row(p, f, Action::OpenOverlay, "Drone settings", "Open");
        heading(p, f, "Audio", None);
        slider(p, f, Setting::Volume, "Volume");
        heading(p, f, "World", None);
        slider(p, f, Setting::SunAzimuth, "Sun azimuth");
        slider(p, f, Setting::SunElevation, "Sun elevation");
        button_row(p, f, Action::ResetSun, "Sun position", "Reset");
        heading(p, f, "Debug", None);
        toggle(p, f, Setting::ShowFps, "Show FPS");
        toggle(p, f, Setting::ShowBake, "Show lighting bake progress");
    });
}

/// A shortcut: its action on the left, its keys on the right.
fn shortcut(page: &mut ChildSpawnerCommands, f: &UiFonts, label: &str, keys: &str) {
    row(page, f, label, |c| {
        c.spawn((
            Node {
                padding: UiRect::axes(px(8.0), px(3.0)),
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(4.0)),
                ..default()
            },
            BackgroundColor(CONTROL),
            BorderColor::all(BUTTON_BORDER),
        ))
        .with_children(|k| {
            k.spawn(text(keys, &f.regular, 13.0, TEXT));
        });
    });
}

fn shortcuts_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::Shortcuts, |p| {
        heading(p, f, "Drone", None);
        shortcut(p, f, "Respawn", "R");
        shortcut(p, f, "Free camera toggle", "Space");
        heading(p, f, "Free camera", None);
        shortcut(p, f, "Fly", "W A S D");
        shortcut(p, f, "Down / up", "Q / E");
        shortcut(p, f, "Faster", "Shift");
        shortcut(p, f, "Look around", "Mouse");
        shortcut(p, f, "Speed up / slow down", "Mouse wheel");
        #[cfg(feature = "dev")]
        shortcut(p, f, "Report mode", "F");
    });
}

/// Shows libfpv's overlay key (players can rebind it in the overlay) after the label.
#[derive(Component)]
struct OverlayKeyLabel(String);

fn show_overlay_key(mut labels: Query<(&OverlayKeyLabel, &mut Text)>) {
    let key = crate::fpv::overlay_key_name();
    for (label, mut text) in &mut labels {
        text.0 = format!("{} ({key})", label.0);
    }
}

/// Not while libfpv's overlay is open: Esc closes that.
fn toggle_menu(
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<State<MenuState>>,
    overlay: Res<crate::fpv::OverlayInput>,
    mut next: ResMut<NextState<MenuState>>,
) {
    if keys.just_pressed(KeyCode::Escape) && !overlay.open && !overlay.wants_input {
        next.set(match state.get() {
            MenuState::Closed => MenuState::Open,
            MenuState::Open => MenuState::Closed,
        });
    }
}

/// The camera controller is released by `camera::pause_camera`, which also watches the menu.
fn open(mut time: ResMut<Time<Virtual>>, mut root: Single<&mut Node, With<MenuRoot>>) {
    time.pause();
    root.display = Display::Flex;
}

fn close(
    mut time: ResMut<Time<Virtual>>,
    mut root: Single<&mut Node, (With<MenuRoot>, Without<DropdownList>)>,
    mut lists: Query<&mut Node, With<DropdownList>>,
    focus: Option<ResMut<InputFocus>>,
) {
    time.unpause();
    root.display = Display::None;
    for mut list in &mut lists {
        list.display = Display::None;
    }
    // a focused toggle or button would also act on Space, which switches to the drone
    if let Some(mut focus) = focus {
        focus.clear();
    }
}

fn on_toggle(change: On<ValueChange<bool>>, controls: Query<&Control>, mut settings: Settings) {
    if let Ok(control) = controls.get(change.source) {
        settings.set_bool(control.0, change.value);
    }
}

fn on_slider(change: On<ValueChange<f32>>, controls: Query<&Control>, mut settings: Settings) {
    if let Ok(control) = controls.get(change.source) {
        settings.set_f32(control.0, change.value);
    }
}

fn on_activate(
    activate: On<Activate>,
    actions: Query<&Action>,
    tabs: Query<&TabButton>,
    heads: Query<&ChildOf, (With<Control>, With<WButton>)>,
    options: Query<&DropdownOption>,
    dropdowns: Query<&Children, With<Dropdown>>,
    mut lists: Query<&mut Node, With<DropdownList>>,
    mut tab: ResMut<MenuTab>,
    mut next: ResMut<NextState<MenuState>>,
    mut settings: Settings,
    mut exit: MessageWriter<AppExit>,
) {
    let entity = activate.entity;
    if let Ok(action) = actions.get(entity) {
        match action {
            Action::Resume => next.set(MenuState::Closed),
            Action::Quit => {
                exit.write(AppExit::Success);
            }
            Action::OpenOverlay => {
                next.set(MenuState::Closed);
                if let Some(api) = crate::fpv::api() {
                    unsafe { (api.overlay_set_open)(1) };
                }
            }
            Action::ResetSun => {
                put!(settings.sun.azimuth, SunAngles::DEFAULT.azimuth);
                put!(settings.sun.elevation, SunAngles::DEFAULT.elevation);
            }
        }
    } else if let Ok(t) = tabs.get(entity) {
        tab.set_if_neq(t.0);
    } else if let Ok(&DropdownOption(s, i)) = options.get(entity) {
        settings.set_choice(s, i);
        for mut list in &mut lists {
            list.display = Display::None;
        }
    } else if let Ok(child_of) = heads.get(entity) {
        // a dropdown head opens its list, closing any other
        let own = dropdowns
            .get(child_of.parent())
            .ok()
            .and_then(|c| c.iter().find(|&e| lists.contains(e)));
        let was_open = own
            .and_then(|e| lists.get(e).ok())
            .is_some_and(|n| n.display != Display::None);
        for mut list in &mut lists {
            list.display = Display::None;
        }
        if let Some(own) = own
            && !was_open
            && let Ok(mut list) = lists.get_mut(own)
        {
            list.display = Display::Flex;
        }
    }
}

/// A click outside an open dropdown closes it.
fn close_dropdowns(
    mouse: Res<ButtonInput<MouseButton>>,
    dropdowns: Query<(&Hovered, &Children), With<Dropdown>>,
    mut lists: Query<&mut Node, With<DropdownList>>,
) {
    if !mouse.get_just_pressed().any(|_| true) {
        return;
    }
    for (hovered, children) in &dropdowns {
        if hovered.0 {
            continue;
        }
        for &child in children {
            if let Ok(mut list) = lists.get_mut(child)
                && list.display != Display::None
            {
                list.display = Display::None;
            }
        }
    }
}

/// Redraws the widgets from the settings.
#[allow(clippy::too_many_arguments)]
fn sync(
    mut commands: Commands,
    settings: Settings,
    tab: Res<MenuTab>,
    mut pages: Query<
        (&Page, &mut Node),
        (
            Without<ToggleKnob>,
            Without<SliderFill>,
            Without<SliderThumb>,
        ),
    >,
    controls: Query<(
        Entity,
        &Control,
        Has<Checked>,
        Has<InteractionDisabled>,
        Option<&SliderValue>,
        Option<&Children>,
    )>,
    mut toggles: Query<&mut BackgroundColor, (With<Checkbox>, Without<HoverBg>)>,
    mut knobs: Query<
        &mut Node,
        (
            With<ToggleKnob>,
            Without<Page>,
            Without<SliderFill>,
            Without<SliderThumb>,
        ),
    >,
    mut fills: Query<
        &mut Node,
        (
            With<SliderFill>,
            Without<Page>,
            Without<ToggleKnob>,
            Without<SliderThumb>,
        ),
    >,
    mut thumbs: Query<
        &mut Node,
        (
            With<SliderThumb>,
            Without<Page>,
            Without<ToggleKnob>,
            Without<SliderFill>,
        ),
    >,
    mut labels: Query<(&ValueLabel, &mut Text)>,
    options: Query<(&DropdownOption, &Children)>,
    mut option_text: Query<&mut TextColor>,
) {
    for (page, mut node) in &mut pages {
        let display = if page.0 == *tab {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }

    for (entity, control, checked, disabled, slider_value, children) in &controls {
        let s = control.0;
        let enabled = settings.enabled(s);
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<InteractionDisabled>();
            } else {
                commands.entity(entity).insert(InteractionDisabled);
            }
        }
        let children = children
            .map(|c| c.iter().collect::<Vec<_>>())
            .unwrap_or_default();
        if let Ok(mut track) = toggles.get_mut(entity) {
            let on = settings.get_bool(s);
            if on != checked {
                if on {
                    commands.entity(entity).insert(Checked);
                } else {
                    commands.entity(entity).remove::<Checked>();
                }
            }
            let color = if on { TOGGLE_ON } else { CONTROL_BORDER };
            track.set_if_neq(BackgroundColor(if enabled {
                color
            } else {
                color.with_alpha(0.4)
            }));
            for &child in &children {
                if let Ok(mut knob) = knobs.get_mut(child) {
                    let inset = (TOGGLE_H - KNOB) / 2.0;
                    let left = px(if on { TOGGLE_W - KNOB - inset } else { inset });
                    if knob.left != left {
                        knob.left = left;
                    }
                }
            }
        }
        if let Some(value) = slider_value {
            let v = settings.get_f32(s);
            if value.0 != v {
                commands.entity(entity).insert(SliderValue(v));
            }
            let (min, max, _) = s.range();
            let offset = ((v - min) / (max - min)).clamp(0.0, 1.0) * (SLIDER_W - THUMB);
            for &child in &children {
                if let Ok(mut fill) = fills.get_mut(child) {
                    let width = px(offset + THUMB / 2.0);
                    if fill.width != width {
                        fill.width = width;
                    }
                }
                if let Ok(mut thumb) = thumbs.get_mut(child) {
                    if thumb.left != px(offset) {
                        thumb.left = px(offset);
                    }
                }
            }
        }
    }

    for (label, mut text) in &mut labels {
        let value = settings.format(label.0);
        if text.0 != value {
            text.0 = value;
        }
    }
    for (&DropdownOption(s, i), children) in &options {
        let color = if settings.get_choice(s) == i {
            ACCENT
        } else {
            TEXT
        };
        for &child in children {
            if let Ok(mut c) = option_text.get_mut(child) {
                c.set_if_neq(TextColor(color));
            }
        }
    }
}

/// Tabs and buttons light up under the pointer; the open tab stays lit.
fn hover(
    tab: Res<MenuTab>,
    mut tabs: Query<(&TabButton, &Hovered, &mut BackgroundColor), Without<HoverBg>>,
    mut buttons: Query<(
        &HoverBg,
        &Hovered,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
    )>,
) {
    for (button, hovered, mut bg) in &mut tabs {
        bg.set_if_neq(BackgroundColor(if button.0 == *tab || hovered.0 {
            SELECTED
        } else {
            Color::NONE
        }));
    }
    for (colors, hovered, disabled, mut bg) in &mut buttons {
        bg.set_if_neq(BackgroundColor(if hovered.0 && !disabled {
            colors.hover
        } else {
            colors.normal
        }));
    }
}

/// Escape while typing in a number field leaves the field, not the menu.
fn not_editing(focus: Option<Res<InputFocus>>, fields: Query<(), With<NumberField>>) -> bool {
    focus
        .and_then(|f| f.get())
        .is_none_or(|e| !fields.contains(e))
}

/// Enter applies a number field (by leaving it); Escape discards the edit.
fn on_field_key(
    input: On<FocusedInput<KeyboardInput>>,
    mut fields: Query<&mut NumberField>,
    mut focus: ResMut<InputFocus>,
) {
    let Ok(mut field) = fields.get_mut(input.focused_entity) else {
        return;
    };
    if !input.input.state.is_pressed() {
        return;
    }
    match input.input.key_code {
        KeyCode::Escape => field.editing = false,
        KeyCode::Enter | KeyCode::NumpadEnter => focus.clear(),
        _ => {}
    }
}

/// Applies a number field when it loses focus, and otherwise shows the current value.
fn number_fields(
    focus: Option<Res<InputFocus>>,
    mut settings: Settings,
    mut fields: Query<(Entity, &mut NumberField, &mut EditableText, &ChildOf)>,
    mut boxes: Query<&mut BorderColor>,
) {
    let focused = focus.and_then(|f| f.get());
    for (entity, mut field, mut editable, child_of) in &mut fields {
        let is_focused = focused == Some(entity);
        if is_focused {
            if !field.editing {
                field.editing = true;
            }
        } else {
            if field.editing {
                field.editing = false;
                if let Ok(v) = editable.value().to_string().trim().parse::<f32>() {
                    settings.set_f32(field.setting, v);
                }
            }
            let shown = settings.format(field.setting);
            if editable.value().to_string() != shown {
                editable.editor_mut().set_text(&shown);
            }
        }
        if let Ok(mut border) = boxes.get_mut(child_of.parent()) {
            border.set_if_neq(BorderColor::all(if is_focused {
                ACCENT
            } else {
                CONTROL_BORDER
            }));
        }
    }
}
