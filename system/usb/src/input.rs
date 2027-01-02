//! From reports of keyboards and mice to events for /dev/input.
use crate::report::Layout;
use abi::InputEvent;
use alloc::{vec, vec::Vec};

/// How a PS/2 keyboard repeats a key that is held, unless told otherwise
const REPEAT_AFTER_MS: u64 = 500;
const REPEAT_EVERY_MS: u64 = 92;

/// Scan codes of the keys, as `InputEvent` has them, by HID usage from 4 on.
/// 0: there is none.
#[rustfmt::skip]
const CODES: [u8; 0x88 - 4] = [
    // A to Z
    0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32,
    0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    // 1 to 9 and 0
    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B,
    // Enter, Esc, Backspace, Tab, space, and the keys of punctuation
    0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35,
    // Caps Lock, F1 to F12
    0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
    // Print Screen, Scroll Lock, Pause (which the PS/2 driver ignores, too)
    0xB7, 0x46, 0,
    // Insert, Home, Page Up, Delete, End, Page Down, right, left, down, up
    0xD2, 0xC7, 0xC9, 0xD3, 0xCF, 0xD1, 0xCD, 0xCB, 0xD0, 0xC8,
    // Num Lock, keypad: / * - + Enter, 1 to 9, 0 and the decimal point
    0x45, 0xB5, 0x37, 0x4A, 0x4E, 0x9C, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53,
    // The key next to the left shift, Menu, Power, keypad =
    0x56, 0xDD, 0xDE, 0x59,
    // F13 and others that no PS/2 keyboard has
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    // Keypad comma; unused; the key next to the right shift
    0x7E, 0, 0x73,
];
/// Left Ctrl, Shift, Alt, Windows, then the right ones
const MODIFIERS: [u8; 8] = [0x1D, 0x2A, 0x38, 0xDB, 0x9D, 0x36, 0xB8, 0xDC];

/// The codes of the keys that one keyboard holds down
#[derive(Default)]
pub struct Keyboard(Vec<u8>);

pub struct Mouse {
    pub layout: Layout,
    buttons: u8,
}
impl Mouse {
    pub fn new(layout: Layout) -> Self {
        Self { layout, buttons: 0 }
    }
}

/// All keyboards and mice together
pub struct Input {
    /// How many keyboards hold each key, and how many mice each button
    keys: [u16; 256],
    buttons: [u16; 3],
    /// The key that repeats, and when next
    repeat: Option<(u8, u64)>,
    /// Ready to be sent
    pub events: Vec<InputEvent>,
}

impl Input {
    /// Starts with everything released: an earlier instance of the driver may
    /// have ended while a key was held.
    pub fn new() -> Self {
        let mut input = Self { keys: [0; 256], buttons: [0; 3], repeat: None, events: vec![] };
        for &code in CODES.iter().chain(&MODIFIERS).filter(|&&c| c != 0) {
            input.key_event(code, false);
        }
        input.events.push(InputEvent { kind: InputEvent::MOUSE, ..Default::default() });
        input
    }

    /// A report in the boot protocol: modifiers, an unused byte, up to 6 keys.
    pub fn keyboard(&mut self, keyboard: &mut Keyboard, report: &[u8], now: u64) {
        let modifiers = report.first().copied().unwrap_or(0);
        let mut held: Vec<u8> = (0..8).filter(|i| modifiers >> i & 1 != 0).map(|i| MODIFIERS[i]).collect();
        let keys = report.iter().skip(2).take(6);
        if keys.clone().any(|k| (1..=3).contains(k)) {
            // Too many at once for the keyboard to tell which
            held.extend(keyboard.0.iter().filter(|c| !MODIFIERS.contains(c)));
        } else {
            for &k in keys {
                let code = (k as usize).checked_sub(4).and_then(|i| CODES.get(i)).copied().unwrap_or(0);
                if code != 0 && !held.contains(&code) {
                    held.push(code);
                }
            }
        }
        let before = core::mem::replace(&mut keyboard.0, held);
        for &code in before.iter().filter(|c| !keyboard.0.contains(c)) {
            self.keys[code as usize] -= 1;
            if self.keys[code as usize] == 0 {
                self.key_event(code, false);
                self.repeat.take_if(|r| r.0 == code);
            }
        }
        for &code in keyboard.0.iter().filter(|c| !before.contains(c)) {
            self.keys[code as usize] += 1;
            if self.keys[code as usize] == 1 {
                self.key_event(code, true);
                self.repeat = Some((code, now + REPEAT_AFTER_MS));
            }
        }
    }

    pub fn mouse(&mut self, mouse: &mut Mouse, report: &[u8]) {
        let Some(m) = mouse.layout.read(report) else { return };
        let changed = self.press(mouse, m.buttons);
        if changed || (m.x, m.y, m.wheel) != (0, 0, 0) {
            let short = |v: i32| v.clamp(-i16::MAX as i32, i16::MAX as i32) as i16;
            self.events.push(InputEvent {
                kind: InputEvent::MOUSE,
                state: self.button_state(),
                x: short(m.x),
                y: short(m.y),
                wheel: -short(m.wheel),
            });
        }
    }

    /// A keyboard or mouse is gone: let go of what it held.
    pub fn remove_keyboard(&mut self, mut keyboard: Keyboard) {
        self.keyboard(&mut keyboard, &[], 0);
    }
    pub fn remove_mouse(&mut self, mut mouse: Mouse) {
        if self.press(&mut mouse, 0) {
            self.events.push(InputEvent { kind: InputEvent::MOUSE, state: self.button_state(), ..Default::default() });
        }
    }

    /// When to call `tick`, if nothing else happens
    pub fn due(&self) -> Option<u64> {
        self.repeat.map(|r| r.1)
    }
    pub fn tick(&mut self, now: u64) {
        if let Some((code, due)) = self.repeat.filter(|r| r.1 <= now) {
            self.key_event(code, true);
            // Do not catch up after a delay.
            self.repeat = Some((code, (due + REPEAT_EVERY_MS).max(now + 1)));
        }
    }

    fn key_event(&mut self, code: u8, pressed: bool) {
        self.events.push(InputEvent { kind: InputEvent::KEY, state: pressed as u8, x: code as i16, ..Default::default() });
    }
    /// Returns whether the buttons of all mice together have changed.
    fn press(&mut self, mouse: &mut Mouse, buttons: u8) -> bool {
        let old = self.button_state();
        let before = core::mem::replace(&mut mouse.buttons, buttons);
        for (i, count) in self.buttons.iter_mut().enumerate() {
            *count = *count + (buttons >> i & 1) as u16 - (before >> i & 1) as u16;
        }
        self.button_state() != old
    }
    fn button_state(&self) -> u8 {
        (0..3).map(|i| ((self.buttons[i] != 0) as u8) << i).sum()
    }
}
