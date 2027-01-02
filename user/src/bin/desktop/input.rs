//! The keyboard and the mouse: what they do, and which part of the desktop it
//! concerns.
use super::Desktop;
use alloc::format;
use user::ui::{key, Event, ALT, CTRL, SHIFT};
use user::*;

// Bits of `InputEvent::state`
const LEFT: u8 = 1;
const RIGHT: u8 = 2;

impl Desktop {
    pub fn discard_old_input(&self, input: &Result<u64>) {
        let Ok(fd) = *input else { return };
        let mut buf = [0; 8192];
        while poll(&mut [PollItem { fd, ready: 0 }], 0) == Ok(1) && read(fd, &mut buf).is_ok_and(|n| n > 0) {}
    }

    pub fn read_input(&mut self, fd: u64) {
        let mut buf = [0; InputEvent::SIZE * 64];
        let n = read(fd, &mut buf).unwrap_or(0);
        for e in buf[..n].chunks_exact(InputEvent::SIZE) {
            let e = InputEvent::from_bytes(e.try_into().unwrap());
            match e.kind {
                InputEvent::KEY => self.key(e.x as u16, e.state != 0),
                InputEvent::MOUSE => self.mouse(e),
                _ => {}
            }
        }
        if self.trace.is_some() {
            // Tests wait for this, as the keyboard forgets keys that nobody fetches.
            self.inputs += n / InputEvent::SIZE;
            let _ = write_all(1, format!("input {}\n", self.inputs).as_bytes());
        }
    }

    fn key(&mut self, code: u16, pressed: bool) {
        let bit = match code {
            0x2A | 0x36 => SHIFT,
            0x1D | 0x9D => CTRL,
            0x38 => ALT,
            0xB8 => {
                self.alt_gr = pressed;
                return;
            }
            _ => 0,
        };
        if bit != 0 {
            self.mods = if pressed { self.mods | bit } else { self.mods & !bit };
            return;
        }
        if !pressed {
            return;
        }
        let ch = self.keymap.press(code, self.mods, self.alt_gr);
        if self.menu.is_some() {
            if self.mods & ALT == 0 {
                return self.menu_key(code, ch);
            }
            self.close_menu();
        }
        if self.mods & CTRL != 0 && code == 0x3C {
            // Ctrl+F2
            return self.open_first_menu();
        }
        if self.mods & ALT != 0 && code == key::TAB {
            // Also brings back minimized ones
            if let Some(w) = self.windows.first() {
                self.raise(w.id);
            }
            return;
        }
        if self.mods & ALT != 0 && code == 0x3E {
            // Alt+F4
            self.ask_to_close(self.focused().map_or(0, |w| w.id));
            return;
        }
        if let Some(w) = self.focused() {
            w.send(Event::Key { code, ch, mods: self.mods });
        }
    }

    fn mouse(&mut self, e: InputEvent) {
        self.redraw(self.pointer_area());
        self.pointer.0 = (self.pointer.0 + e.x as i32).clamp(0, self.screen.w - 1);
        self.pointer.1 = (self.pointer.1 + e.y as i32).clamp(0, self.screen.h - 1);
        self.redraw(self.pointer_area());
        let (x, y) = self.pointer;
        let pressed = e.state & !core::mem::replace(&mut self.buttons, e.state);
        if pressed & LEFT != 0 {
            self.click(x, y);
        } else if let Some(grab) = self.grab {
            let button = e.state & LEFT != 0;
            self.drag(grab, x, y, button);
            if !button {
                self.drop_grab();
            }
        } else if pressed & RIGHT != 0 {
            let closed = self.close_menu();
            if self.dock().contains(x, y) {
                self.dock_right_click(x, y);
            } else if !closed {
                self.window_right_click(x, y);
            }
        } else if e.state == 0 {
            self.menu_motion(x, y);
            self.hover(x, y);
        }
        if e.wheel != 0 && self.menu_area().contains(x, y) {
            self.menu_wheel(e.wheel);
        } else if e.wheel != 0 {
            self.window_wheel(e.wheel, x, y);
        }
    }

    fn click(&mut self, x: i32, y: i32) {
        if self.menu_press(x, y) {
            return;
        }
        if self.bar().contains(x, y) {
            self.bar_press(x, y);
        } else if self.dock().contains(x, y) {
            self.dock_click(x, y);
        } else {
            self.window_click(x, y);
        }
    }
}
