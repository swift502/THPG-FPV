//! Escape pause menu: a popup with Display, Drone, Physics and Debug tabs. While it is
//! open, game time is paused and the other key bindings are off (see
//! [`controls_active`]).
//!
//! The widgets are `bevy::ui_widgets` (headless: their state lives in the app's
//! resources); [`sync`] redraws them from those resources every frame the menu
//! is open, so keyboard shortcuts and the menu stay in step.

use std::f32::consts::TAU;

use bevy::{
    anti_alias::dlss::{DlssPerfQualityMode, DlssSuperResolutionSupported},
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
    camera::{DisplaySettings, ExposureCompensation},
    drone::{DroneCam, FlightModel, Rates},
    gi::GiSettings,
    hud::HudSettings,
    report::ReportMode,
    sky::SunAngles,
    world::{DetailDistance, LodMode, Unlit},
};

pub fn plugin(app: &mut App) {
    app.init_state::<MenuState>()
        .init_resource::<MenuTab>()
        .add_systems(Startup, setup)
        .add_systems(Update, gi_progress)
        .add_systems(
            PreUpdate,
            toggle_menu
                .after(InputSystems)
                .before(InputFocusSystems::Dispatch)
                .run_if(crate::report::not_typing)
                .run_if(not_editing),
        )
        .add_systems(OnEnter(MenuState::Open), open)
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

/// Run condition for the app's key bindings: off while the menu is open or a report note is typed.
pub fn controls_active(menu: Res<State<MenuState>>, report: Res<ReportMode>) -> bool {
    *menu.get() == MenuState::Closed && crate::report::not_typing(report)
}

// Colours of the GitHub Copilot app's dark theme.
const PANEL: Color = Color::srgb_u8(0x1e, 0x17, 0x14);
const PANEL_BORDER: Color = Color::srgb_u8(0x39, 0x31, 0x2c);
const DIVIDER: Color = Color::srgb_u8(0x2e, 0x27, 0x22);
const SELECTED: Color = Color::srgb_u8(0x28, 0x22, 0x1d);
const CARD: Color = Color::srgb_u8(0x25, 0x1e, 0x1a);
const TEXT: Color = Color::srgb_u8(0xd4, 0xc4, 0xb0);
const MUTED: Color = Color::srgb_u8(0x9b, 0x97, 0x80);
const CONTROL_BORDER: Color = Color::srgb_u8(0x48, 0x3f, 0x38);
const TOGGLE_ON: Color = Color::srgb_u8(0x89, 0xa0, 0xd2);
const ACCENT: Color = Color::srgb_u8(0x86, 0xb1, 0xd0);
const TRACK: Color = Color::srgb_u8(0x35, 0x2d, 0x28);
const CONTROL: Color = Color::srgb_u8(0x23, 0x1c, 0x1a);
const BUTTON_BORDER: Color = Color::srgb_u8(0x3c, 0x34, 0x2f);
const BUTTON_HOVER: Color = Color::srgb_u8(0x2d, 0x26, 0x22);

// Segoe MDL2 Assets glyphs.
const ICON_DISPLAY: &str = "\u{E7F4}";
const ICON_GRAPHICS: &str = "\u{E790}";
const ICON_DRONE: &str = "\u{E709}";
const ICON_PHYSICS: &str = "\u{E945}";
const ICON_DEBUG: &str = "\u{EBE8}";
const ICON_RESUME: &str = "\u{E768}";
const ICON_QUIT: &str = "\u{E7E8}";
const ICON_CLOSE: &str = "\u{E711}";
const ICON_CHEVRON: &str = "\u{E70D}";

const TOGGLE_W: f32 = 40.0;
const TOGGLE_H: f32 = 20.0;
const KNOB: f32 = 14.0;
const SLIDER_W: f32 = 200.0;
const THUMB: f32 = 14.0;
const DROPDOWN_W: f32 = 180.0;
const NUMBER_W: f32 = 90.0;

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
enum MenuTab {
    #[default]
    Display,
    Graphics,
    Drone,
    Physics,
    Debug,
}

impl MenuTab {
    const ALL: [MenuTab; 5] = [
        MenuTab::Display,
        MenuTab::Graphics,
        MenuTab::Drone,
        MenuTab::Physics,
        MenuTab::Debug,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuTab::Display => "General",
            MenuTab::Graphics => "Graphics",
            MenuTab::Drone => "Drone Setup",
            MenuTab::Physics => "Drone Physics",
            MenuTab::Debug => "Debug",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            MenuTab::Display => ICON_DISPLAY,
            MenuTab::Graphics => ICON_GRAPHICS,
            MenuTab::Drone => ICON_DRONE,
            MenuTab::Physics => ICON_PHYSICS,
            MenuTab::Debug => ICON_DEBUG,
        }
    }
}

/// Every value the menu edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Setting {
    WindowMode,
    Vsync,
    FpsCap,
    Dlss,
    DlssMode,
    ShadowCascades,
    DetailDistance,
    GiRays,
    Fov,
    Tilt,
    RcRate,
    SuperRate,
    Expo,
    /// Read-only: the max rotation rate the rates give.
    MaxRate,
    Mass,
    ThrustWeight,
    MotorResponse,
    RateResponse,
    DragArea,
    VerticalDrag,
    Gravity,
    /// Read-only: the full-throttle top speed the flight model gives.
    TopSpeed,
    Exposure,
    SunAzimuth,
    SunElevation,
    Lod,
    Unlit,
    ShowFps,
    ShowHelp,
    ShowBake,
    Volume,
    Dvr,
}

const FPS_CAPS: [u32; 6] = [0, 60, 120, 144, 165, 240];
const DLSS_MODES: [DlssPerfQualityMode; 6] = [
    DlssPerfQualityMode::Auto,
    DlssPerfQualityMode::Dlaa,
    DlssPerfQualityMode::Quality,
    DlssPerfQualityMode::Balanced,
    DlssPerfQualityMode::Performance,
    DlssPerfQualityMode::UltraPerformance,
];
const GI_RAYS: [u32; 4] = [32, 64, 128, 256];
const LOD_MODES: [LodMode; 3] = [LodMode::Auto, LodMode::FullDetail, LodMode::Lod];

impl Setting {
    /// Slider minimum, maximum and step.
    fn range(self) -> (f32, f32, f32) {
        match self {
            Setting::DetailDistance => (0.0, 300.0, 10.0),
            Setting::Fov => (60.0, 170.0, 1.0),
            Setting::Tilt => (-30.0, 90.0, 1.0),
            Setting::RcRate => (0.01, 2.55, 0.01),
            Setting::SuperRate => (0.0, 0.99, 0.01),
            Setting::Expo => (0.0, 1.0, 0.01),
            Setting::Mass => (100.0, 1500.0, 10.0),
            Setting::ThrustWeight => (1.0, 15.0, 0.1),
            Setting::MotorResponse | Setting::RateResponse => (0.0, 200.0, 1.0),
            Setting::DragArea => (20.0, 1000.0, 1.0),
            Setting::VerticalDrag => (0.2, 5.0, 0.1),
            Setting::Gravity => (0.0, 20.0, 0.01),
            Setting::Exposure => (-8.0, 8.0, 0.5),
            Setting::SunAzimuth => (0.0, 359.0, 1.0),
            Setting::SunElevation => (-11.0, 89.0, 1.0),
            _ => (0.0, 1.0, 0.01),
        }
    }

    fn options(self) -> &'static [&'static str] {
        match self {
            Setting::WindowMode => &["Windowed", "Fullscreen borderless"],
            Setting::FpsCap => &["Off", "60", "120", "144", "165", "240"],
            Setting::DlssMode => &[
                "Auto",
                "DLAA",
                "Quality",
                "Balanced",
                "Performance",
                "Ultra performance",
            ],
            Setting::ShadowCascades => &["Low", "Medium", "High"],
            Setting::Lod => &["Auto", "Full detail", "LOD shells"],
            Setting::GiRays => &["Off", "Low", "Medium", "High", "Ultra"],
            _ => &[],
        }
    }
}

/// The resources behind the settings, read and written by [`Setting`].
#[derive(SystemParam)]
struct Settings<'w> {
    display: ResMut<'w, DisplaySettings>,
    dlss_supported: Option<Res<'w, DlssSuperResolutionSupported>>,
    hud: ResMut<'w, HudSettings>,
    rates: ResMut<'w, Rates>,
    flight: ResMut<'w, FlightModel>,
    cam: ResMut<'w, DroneCam>,
    ev: ResMut<'w, ExposureCompensation>,
    sun: ResMut<'w, SunAngles>,
    lod: ResMut<'w, LodMode>,
    detail: ResMut<'w, DetailDistance>,
    unlit: ResMut<'w, Unlit>,
    gi: ResMut<'w, GiSettings>,
    audio: ResMut<'w, crate::audio::AudioSettings>,
    dvr: ResMut<'w, crate::dvr::DvrSettings>,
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
    fn enabled(&self, s: Setting) -> bool {
        match s {
            Setting::Dlss => self.dlss_supported.is_some(),
            Setting::DlssMode => self.dlss_supported.is_some() && self.display.dlss,
            _ => true,
        }
    }

    fn get_bool(&self, s: Setting) -> bool {
        match s {
            Setting::Vsync => self.display.vsync,
            Setting::Dlss => self.display.dlss && self.dlss_supported.is_some(),
            Setting::Unlit => self.unlit.0,
            Setting::ShowFps => self.hud.fps,
            Setting::ShowHelp => self.hud.help,
            Setting::ShowBake => self.hud.bake,
            Setting::Dvr => self.dvr.enabled,
            _ => false,
        }
    }

    fn set_bool(&mut self, s: Setting, v: bool) {
        match s {
            Setting::Vsync => put!(self.display.vsync, v),
            Setting::Dlss => put!(self.display.dlss, v),
            Setting::Unlit => put!(self.unlit.0, v),
            Setting::ShowFps => put!(self.hud.fps, v),
            Setting::ShowHelp => put!(self.hud.help, v),
            Setting::ShowBake => put!(self.hud.bake, v),
            Setting::Dvr => put!(self.dvr.enabled, v),
            _ => {}
        }
    }

    fn get_f32(&self, s: Setting) -> f32 {
        match s {
            Setting::DetailDistance => self.detail.0,
            Setting::Fov => self.cam.fov,
            Setting::Tilt => self.cam.tilt,
            Setting::RcRate => self.rates.rc_rate,
            Setting::SuperRate => self.rates.super_rate,
            Setting::Expo => self.rates.rc_expo,
            Setting::MaxRate => crate::drone::betaflight_rate(
                1.0,
                self.rates.rc_rate,
                self.rates.super_rate,
                self.rates.rc_expo,
            ),
            Setting::Mass => self.flight.mass,
            Setting::ThrustWeight => self.flight.thrust_weight,
            Setting::MotorResponse => self.flight.motor_response,
            Setting::RateResponse => self.flight.rate_response,
            Setting::DragArea => self.flight.drag_area,
            Setting::VerticalDrag => self.flight.vertical_drag,
            Setting::Gravity => self.flight.gravity,
            Setting::TopSpeed => self.flight.top_speed(),
            Setting::Exposure => self.ev.0,
            Setting::SunAzimuth => self.sun.azimuth.rem_euclid(TAU).to_degrees(),
            Setting::SunElevation => self.sun.elevation.to_degrees(),
            Setting::Volume => self.audio.volume,
            _ => 0.0,
        }
    }

    fn set_f32(&mut self, s: Setting, v: f32) {
        let (min, max, step) = s.range();
        let v = ((v / step).round() * step).clamp(min, max);
        match s {
            Setting::DetailDistance => put!(self.detail.0, v),
            Setting::Fov => put!(self.cam.fov, v),
            Setting::Tilt => put!(self.cam.tilt, v),
            Setting::RcRate => put!(self.rates.rc_rate, v),
            Setting::SuperRate => put!(self.rates.super_rate, v),
            Setting::Expo => put!(self.rates.rc_expo, v),
            Setting::Mass => put!(self.flight.mass, v),
            Setting::ThrustWeight => put!(self.flight.thrust_weight, v),
            Setting::MotorResponse => put!(self.flight.motor_response, v),
            Setting::RateResponse => put!(self.flight.rate_response, v),
            Setting::DragArea => put!(self.flight.drag_area, v),
            Setting::VerticalDrag => put!(self.flight.vertical_drag, v),
            Setting::Gravity => put!(self.flight.gravity, v),
            Setting::Exposure => put!(self.ev.0, v),
            Setting::SunAzimuth => put!(self.sun.azimuth, v.to_radians()),
            Setting::SunElevation => put!(self.sun.elevation, v.to_radians()),
            Setting::Volume => put!(self.audio.volume, v),
            _ => {}
        }
    }

    fn get_choice(&self, s: Setting) -> usize {
        match s {
            Setting::WindowMode => self.display.fullscreen as usize,
            Setting::FpsCap => FPS_CAPS
                .iter()
                .position(|&c| c == self.display.fps_cap)
                .unwrap_or(0),
            Setting::DlssMode => DLSS_MODES
                .iter()
                .position(|&m| m == self.display.dlss_mode)
                .unwrap_or(0),
            Setting::ShadowCascades => self.display.shadow_cascades.clamp(2, 4) as usize - 2,
            Setting::Lod => LOD_MODES.iter().position(|&m| m == *self.lod).unwrap_or(0),
            Setting::GiRays if !self.gi.enabled => 0,
            Setting::GiRays => GI_RAYS
                .iter()
                .position(|&r| r == self.gi.rays)
                .map_or(0, |i| i + 1),
            _ => 0,
        }
    }

    fn set_choice(&mut self, s: Setting, i: usize) {
        match s {
            Setting::WindowMode => put!(self.display.fullscreen, i == 1),
            Setting::FpsCap => put!(self.display.fps_cap, FPS_CAPS[i]),
            Setting::DlssMode => put!(self.display.dlss_mode, DLSS_MODES[i]),
            Setting::ShadowCascades => put!(self.display.shadow_cascades, i as u32 + 2),
            Setting::Lod => put!(*self.lod, LOD_MODES[i]),
            Setting::GiRays => {
                put!(self.gi.enabled, i > 0);
                if i > 0 {
                    put!(self.gi.rays, GI_RAYS[i - 1]);
                }
            }
            _ => {}
        }
    }

    /// The value as shown next to its control.
    fn format(&self, s: Setting) -> String {
        let v = self.get_f32(s);
        match s {
            Setting::Fov | Setting::Tilt | Setting::SunAzimuth | Setting::SunElevation => {
                format!("{v:.0}°")
            }
            Setting::RcRate | Setting::SuperRate | Setting::Expo => format!("{v:.2}"),
            Setting::MaxRate => format!("max {v:.0}°/s"),
            Setting::Mass => format!("{v:.0} g"),
            Setting::ThrustWeight => format!("{v:.1}:1  ({:.0} m/s²)", self.flight.thrust()),
            Setting::MotorResponse | Setting::RateResponse if v == 0.0 => "instant".into(),
            Setting::MotorResponse | Setting::RateResponse => format!("{v:.0} ms"),
            Setting::DragArea => format!("{v:.0} cm²"),
            Setting::VerticalDrag => format!("×{v:.1}"),
            Setting::TopSpeed => format!("top speed {v:.0} km/h"),
            Setting::Gravity => format!("{v:.2} m/s²"),
            Setting::Exposure => format!("{v:+.1} EV"),
            Setting::DetailDistance => format!("{v:.0} m"),
            Setting::Volume => format!("{:.0} %", v * 100.0),
            Setting::WindowMode
            | Setting::FpsCap
            | Setting::DlssMode
            | Setting::ShadowCascades
            | Setting::Lod
            | Setting::GiRays => s.options()[self.get_choice(s)].into(),
            _ => String::new(),
        }
    }

    fn description(&self, s: Setting) -> &'static str {
        match s {
            Setting::WindowMode => "Alt+Enter toggles",
            Setting::Vsync => "Syncs frames to the display. Off for the lowest input lag",
            Setting::FpsCap => "Limits the frame rate, waiting before input is read",
            Setting::Dlss if self.dlss_supported.is_none() => "Needs an NVIDIA RTX GPU",
            Setting::Dlss => "NVIDIA DLSS upscaling, also anti-aliases",
            Setting::DlssMode => "Render resolution: lower is faster",
            Setting::ShadowCascades => {
                "Sharp sun shadows further out. Each step draws the scene once more"
            }
            Setting::DetailDistance => {
                "How far past each zone full detail shows before its LOD shell. Lower is faster"
            }
            Setting::GiRays => {
                "Bounced light. Higher traces more rays per light probe: smoother, fewer leaks, longer bakes. Rebakes"
            }
            Setting::Fov => "Horizontal field of view of the FPV camera. Left / right arrows",
            Setting::Tilt => "Camera uptilt. Up / down arrows",
            Setting::RcRate => "Betaflight RC rate: the rotation rate around centre stick",
            Setting::SuperRate => "Betaflight super rate: boosts the rate towards full stick",
            Setting::Expo => "Betaflight RC expo: softens the sticks around centre",
            Setting::Mass => "All-up weight. Heavier carries more momentum against the air",
            Setting::ThrustWeight => "Full-throttle thrust over weight: punch-outs and climb",
            Setting::MotorResponse => "Motor spool-up lag. 0 is instant, real quads about 20-40 ms",
            Setting::RateResponse => "How quickly rotation follows the sticks. 0 is instant",
            Setting::DragArea => "Drag coefficient × frontal area: top speed and how fast it slows",
            Setting::VerticalDrag => {
                "Drag through the props relative to sideways. Higher grips in turns"
            }
            Setting::Gravity => "Earth: 9.81",
            Setting::Exposure => "Exposure compensation. + / - keys",
            Setting::SunAzimuth => "Sun direction. Left / right arrows in free camera",
            Setting::SunElevation => "Sun height. Up / down arrows in free camera",
            Setting::Lod => {
                "Which scenes show: full detail near zones, LOD shells further out. L key"
            }
            Setting::Unlit => "Shows textures without lighting. U key",
            Setting::ShowFps => "Frame rate, top right",
            Setting::ShowHelp => "Key bindings, bottom left",
            Setting::ShowBake => "Lighting bake progress, bottom centre",
            Setting::Volume => "Drone motor sound",
            Setting::Dvr => {
                "Digital FPV goggle look in drone mode: sharpening, colour fringes, grain"
            }
            Setting::MaxRate | Setting::TopSpeed => "",
        }
    }
}

#[derive(Resource)]
struct UiFonts {
    regular: Handle<Font>,
    semibold: Handle<Font>,
    icons: Handle<Font>,
}

impl UiFonts {
    fn load(fonts: &mut Assets<Font>) -> Self {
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

fn text(content: impl Into<String>, font: &Handle<Font>, size: f32, color: Color) -> impl Bundle {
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
struct Description(Setting);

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
    ResetDrone,
    ResetPhysics,
}

/// Buttons that light up under the pointer.
#[derive(Component)]
struct HoverBg {
    normal: Color,
    hover: Color,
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
                        display_page(content, &f);
                        graphics_page(content, &f);
                        drone_page(content, &f);
                        physics_page(content, &f);
                        debug_page(content, &f);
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

/// Bottom centre while the lighting bakes: a small menu-styled panel with a label and a bar.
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
                padding: UiRect::axes(px(16.0), px(10.0)),
                border: UiRect::all(px(1.0)),
                border_radius: BorderRadius::all(px(8.0)),
                ..default()
            },
            BackgroundColor(PANEL),
            BorderColor::all(PANEL_BORDER),
            BoxShadow::new(
                Color::srgba(0.0, 0.0, 0.0, 0.6),
                px(0.0),
                px(4.0),
                px(0.0),
                px(16.0),
            ),
            children![
                (GiBarText, text("", &f.regular, 13.0, TEXT)),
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
                card.spawn(text("THPG Drone", &f.semibold, 14.0, TEXT));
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
            for (action, icon, label) in [
                (Action::Resume, ICON_RESUME, "Resume"),
                (Action::Quit, ICON_QUIT, "Quit"),
            ] {
                side.spawn((
                    WButton,
                    action,
                    Hovered::default(),
                    HoverBg {
                        normal: Color::NONE,
                        hover: SELECTED,
                    },
                    nav_item(),
                    BackgroundColor(Color::NONE),
                ))
                .with_children(|b| {
                    b.spawn(text(icon, &f.icons, 14.0, TEXT));
                    b.spawn(text(label, &f.regular, 14.0, TEXT));
                });
            }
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
                margin: UiRect::bottom(px(8.0)),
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
        margin: UiRect::new(px(0.0), px(0.0), px(14.0), px(2.0)),
        ..default()
    })
    .with_children(|h| {
        h.spawn(text(label, &f.semibold, 13.0, MUTED));
        if let Some(s) = value {
            h.spawn((ValueLabel(s), text("", &f.regular, 12.0, MUTED)));
        }
    });
}

/// A row: label and description on the left, `control` on the right.
fn row(
    page: &mut ChildSpawnerCommands,
    f: &UiFonts,
    s: Setting,
    label: &str,
    control: impl FnOnce(&mut ChildSpawnerCommands),
) {
    page.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        column_gap: px(16.0),
        padding: UiRect::vertical(px(7.0)),
        ..default()
    })
    .with_children(|r| {
        r.spawn(Node {
            flex_direction: FlexDirection::Column,
            flex_shrink: 1.0,
            ..default()
        })
        .with_children(|l| {
            l.spawn(text(label, &f.semibold, 14.0, TEXT));
            l.spawn((Description(s), text("", &f.regular, 12.0, MUTED)));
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
    row(page, f, s, label, |c| {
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
    row(page, f, s, label, |c| {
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

/// A text field for typed values: Enter or clicking away applies, Escape reverts.
fn number(page: &mut ChildSpawnerCommands, f: &UiFonts, s: Setting, label: &str) {
    row(page, f, s, label, |c| {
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
    row(page, f, s, label, |c| {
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
    description: &str,
    caption: &str,
) {
    page.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        padding: UiRect::vertical(px(7.0)),
        ..default()
    })
    .with_children(|r| {
        r.spawn(Node {
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .with_children(|l| {
            l.spawn(text(label, &f.semibold, 14.0, TEXT));
            l.spawn(text(description, &f.regular, 12.0, MUTED));
        });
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
        dropdown(p, f, Setting::WindowMode, "Window mode");
        toggle(p, f, Setting::Vsync, "V-sync");
        dropdown(p, f, Setting::FpsCap, "Frame rate cap");
        heading(p, f, "DLSS", None);
        toggle(p, f, Setting::Dlss, "DLSS");
        dropdown(p, f, Setting::DlssMode, "DLSS mode");
        heading(p, f, "Video feed", None);
        toggle(p, f, Setting::Dvr, "Digital video effect");
        heading(p, f, "Audio", None);
        slider(p, f, Setting::Volume, "Volume");
    });
}

fn graphics_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::Graphics, |p| {
        dropdown(p, f, Setting::ShadowCascades, "Shadows");
        dropdown(p, f, Setting::GiRays, "Global illumination");
        slider(p, f, Setting::DetailDistance, "Detail distance");
    });
}

fn drone_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::Drone, |p| {
        heading(p, f, "Camera", None);
        slider(p, f, Setting::Fov, "Field of view");
        slider(p, f, Setting::Tilt, "Camera tilt");
        heading(p, f, "Rates", Some(Setting::MaxRate));
        number(p, f, Setting::RcRate, "RC rate");
        number(p, f, Setting::SuperRate, "Super rate");
        number(p, f, Setting::Expo, "RC expo");
        button_row(
            p,
            f,
            Action::ResetDrone,
            "Reset drone settings",
            "Camera and rates",
            "Reset",
        );
    });
}

fn physics_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::Physics, |p| {
        heading(p, f, "Drone", None);
        slider(p, f, Setting::Mass, "Mass");
        slider(p, f, Setting::ThrustWeight, "Thrust to weight");
        slider(p, f, Setting::Gravity, "Gravity");
        heading(p, f, "Response", None);
        slider(p, f, Setting::MotorResponse, "Motor response");
        slider(p, f, Setting::RateResponse, "Rate response");
        heading(p, f, "Air resistance", Some(Setting::TopSpeed));
        slider(p, f, Setting::DragArea, "Drag area");
        slider(p, f, Setting::VerticalDrag, "Vertical drag");
        button_row(
            p,
            f,
            Action::ResetPhysics,
            "Reset physics",
            "The flight model",
            "Reset",
        );
    });
}

fn debug_page(content: &mut ChildSpawnerCommands, f: &UiFonts) {
    page(content, f, MenuTab::Debug, |p| {
        heading(p, f, "Lighting", None);
        slider(p, f, Setting::Exposure, "Exposure");
        slider(p, f, Setting::SunAzimuth, "Sun azimuth");
        slider(p, f, Setting::SunElevation, "Sun elevation");
        toggle(p, f, Setting::Unlit, "Unlit");
        heading(p, f, "World", None);
        dropdown(p, f, Setting::Lod, "Level of detail");
        heading(p, f, "Overlay", None);
        toggle(p, f, Setting::ShowFps, "Show FPS");
        toggle(p, f, Setting::ShowHelp, "Show controls help");
        toggle(p, f, Setting::ShowBake, "Show lighting bake progress");
    });
}

fn toggle_menu(
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<State<MenuState>>,
    mut next: ResMut<NextState<MenuState>>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        next.set(match state.get() {
            MenuState::Closed => MenuState::Open,
            MenuState::Open => MenuState::Closed,
        });
    }
}

/// The camera controller is released by `report::pause_camera`, which also watches the menu.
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
            Action::ResetDrone => {
                settings.rates.set_if_neq(Rates::default());
                settings.cam.set_if_neq(DroneCam::default());
            }
            Action::ResetPhysics => {
                settings.flight.set_if_neq(FlightModel::default());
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
    mut labels: Query<(&ValueLabel, &mut Text), Without<Description>>,
    mut descriptions: Query<(&Description, &mut Text), Without<ValueLabel>>,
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
    for (description, mut text) in &mut descriptions {
        let value = settings.description(description.0);
        if text.0 != value {
            text.0 = value.into();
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
