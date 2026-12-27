//! Keyboard and mouse to libfpv: its drone controls and its overlay (F8).

use std::{collections::HashSet, ffi::CString};

use bevy::{
    input::{
        ButtonState,
        keyboard::KeyboardInput,
        mouse::{MouseScrollUnit, MouseWheel},
    },
    prelude::*,
    window::PrimaryWindow,
};

use KeyCode as K;

use super::{api, drone::CamMode};
use crate::ui::menu::{MenuState, Typing};

/// The overlay's state at the start of the frame, before this frame's input reached it.
#[derive(Resource, Default)]
pub struct OverlayInput {
    pub wants_input: bool,
    pub open: bool,
}

/// Run condition: the overlay doesn't take the keyboard and mouse.
pub fn overlay_released(overlay: Res<OverlayInput>) -> bool {
    !overlay.wants_input
}

/// Our own keys, kept from libfpv while it doesn't have the keyboard.
const OWN_KEYS: [KeyCode; 5] = [K::Escape, K::Space, K::KeyR, K::KeyM, K::F12];
/// Spawn selection's keys, kept from libfpv there.
const SPAWN_KEYS: [KeyCode; 2] = [K::ArrowLeft, K::ArrowRight];

/// `fpv_key`: letters and digits by physical position, as uppercase ASCII; F1-F12 from 273.
const LETTERS: [KeyCode; 26] = [
    K::KeyA,
    K::KeyB,
    K::KeyC,
    K::KeyD,
    K::KeyE,
    K::KeyF,
    K::KeyG,
    K::KeyH,
    K::KeyI,
    K::KeyJ,
    K::KeyK,
    K::KeyL,
    K::KeyM,
    K::KeyN,
    K::KeyO,
    K::KeyP,
    K::KeyQ,
    K::KeyR,
    K::KeyS,
    K::KeyT,
    K::KeyU,
    K::KeyV,
    K::KeyW,
    K::KeyX,
    K::KeyY,
    K::KeyZ,
];
const DIGITS: [KeyCode; 10] = [
    K::Digit0,
    K::Digit1,
    K::Digit2,
    K::Digit3,
    K::Digit4,
    K::Digit5,
    K::Digit6,
    K::Digit7,
    K::Digit8,
    K::Digit9,
];
const F_KEYS: [KeyCode; 12] = [
    K::F1,
    K::F2,
    K::F3,
    K::F4,
    K::F5,
    K::F6,
    K::F7,
    K::F8,
    K::F9,
    K::F10,
    K::F11,
    K::F12,
];
const F1: i32 = 273;

/// The other `fpv_key` codes, with their labels.
const NAMED_KEYS: [(KeyCode, i32, &str); 22] = [
    (K::Tab, 9, "Tab"),
    (K::Enter, 13, "Enter"),
    (K::NumpadEnter, 13, "Enter"),
    (K::Escape, 27, "Esc"),
    (K::Space, 32, "Space"),
    (K::ArrowLeft, 256, "Left"),
    (K::ArrowRight, 257, "Right"),
    (K::ArrowUp, 258, "Up"),
    (K::ArrowDown, 259, "Down"),
    (K::PageUp, 260, "Page Up"),
    (K::PageDown, 261, "Page Down"),
    (K::Home, 262, "Home"),
    (K::End, 263, "End"),
    (K::Insert, 264, "Insert"),
    (K::Delete, 265, "Delete"),
    (K::Backspace, 266, "Backspace"),
    (K::ShiftLeft, 267, "Left Shift"),
    (K::ShiftRight, 268, "Right Shift"),
    (K::ControlLeft, 269, "Left Ctrl"),
    (K::ControlRight, 270, "Right Ctrl"),
    (K::AltLeft, 271, "Left Alt"),
    (K::AltRight, 272, "Right Alt"),
];

/// A key's `fpv_key` code.
fn key_code(key: KeyCode) -> Option<i32> {
    let index = |keys: &[KeyCode]| keys.iter().position(|&k| k == key).map(|i| i as i32);
    index(&LETTERS)
        .map(|i| 'A' as i32 + i)
        .or_else(|| index(&DIGITS).map(|i| '0' as i32 + i))
        .or_else(|| index(&F_KEYS).map(|i| F1 + i))
        .or_else(|| NAMED_KEYS.iter().find(|k| k.0 == key).map(|k| k.1))
}

/// A `fpv_key` code's label; unknown codes read as the default overlay key, F8.
fn key_name(code: i32) -> String {
    match code {
        48..=57 | 65..=90 => char::from(code as u8).to_string(),
        F1..=284 => format!("F{}", code - F1 + 1),
        _ => NAMED_KEYS
            .iter()
            .find(|k| k.1 == code)
            .map_or("F8", |k| k.2)
            .into(),
    }
}

/// The key that opens the overlay, as players bind it in the overlay: libfpv has no getter, so it
/// is read from `overlayToggleKey` in its settings.json. F8 when unset.
pub fn overlay_key_name() -> String {
    let path = super::DATA_DIR
        .get()
        .cloned()
        .or_else(|| std::env::var_os("APPDATA").map(|d| std::path::Path::new(&d).join("libfpv")))
        .map(|d| d.join("settings.json"));
    let key = path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("overlayToggleKey")?.as_i64())
        .unwrap_or(280) as i32;
    key_name(key)
}

/// Keyboard and mouse to libfpv. Everything goes while the overlay has the input; otherwise every
/// key but [`OWN_KEYS`] (and in spawn selection [`SPAWN_KEYS`]), and nothing while the pause menu is open or a report note is typed.
#[allow(clippy::too_many_arguments)]
pub fn forward_input(
    mut overlay: ResMut<OverlayInput>,
    mut keys: MessageReader<KeyboardInput>,
    mut wheel: MessageReader<MouseWheel>,
    buttons: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    menu: Res<State<MenuState>>,
    mode: Res<State<CamMode>>,
    typing: Typing,
    mut down: Local<HashSet<i32>>,
) {
    let Some(api) = api() else {
        keys.clear();
        wheel.clear();
        return;
    };
    // SAFETY: all calls below take plain values or valid C strings
    unsafe {
        overlay.wants_input = (api.overlay_wants_input)() != 0;
        overlay.open = (api.overlay_is_open)() != 0;
        let capture = overlay.wants_input;
        let game = *menu.get() == MenuState::Closed && !typing.active();
        let own = |key| {
            OWN_KEYS.contains(&key) || (*mode.get() == CamMode::Spawn && SPAWN_KEYS.contains(&key))
        };

        (api.overlay_set_display)(window.width(), window.height(), window.scale_factor());
        if !window.focused {
            for key in down.drain() {
                (api.input_key)(key, 0);
            }
        }
        for event in keys.read() {
            let Some(key) = key_code(event.key_code) else {
                continue;
            };
            match event.state {
                ButtonState::Pressed if !event.repeat => {
                    // F12 is our screenshot, even while the overlay has the keyboard
                    let forward = window.focused
                        && event.key_code != K::F12
                        && (capture || (game && !own(event.key_code)));
                    if forward && down.insert(key) {
                        (api.input_key)(key, 1);
                    }
                }
                ButtonState::Released if down.remove(&key) => {
                    (api.input_key)(key, 0);
                }
                _ => {}
            }
            if capture
                && event.state == ButtonState::Pressed
                && let Some(text) = &event.text
                && !text.chars().any(char::is_control)
                && let Ok(text) = CString::new(text.as_str())
            {
                (api.overlay_text)(text.as_ptr());
            }
        }

        if let Some(cursor) = window.cursor_position() {
            (api.overlay_mouse_move)(cursor.x, cursor.y);
        }
        for (index, button) in [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .enumerate()
        {
            if buttons.just_pressed(button) {
                (api.overlay_mouse_button)(index as i32, 1);
            }
            if buttons.just_released(button) {
                (api.overlay_mouse_button)(index as i32, 0);
            }
        }
        for event in wheel.read() {
            let lines = match event.unit {
                MouseScrollUnit::Line => 1.0,
                MouseScrollUnit::Pixel => 1.0 / 100.0,
            };
            (api.overlay_mouse_wheel)(event.x * lines, event.y * lines);
        }
    }
}
