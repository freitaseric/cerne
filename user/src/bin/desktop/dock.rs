//! The panel at the bottom: programs to start, the clock, shutting down.
use super::{menu::MENU, Desktop};
use user::ui::{color, rect, text_width, Canvas, Rect, CH};
use user::*;

pub const PANEL_H: i32 = 32;
const APPS: [(&str, &str); 5] = [
    ("Terminal", "/bin/terminal"),
    ("Editor", "/bin/editor"),
    ("Files", "/bin/files"),
    ("Calculator", "/bin/calculator"),
    ("Monitor", "/bin/monitor"),
];
pub const SHUT_DOWN: &str = "Shut down";
pub const CONFIRM: &str = "Really?";

impl Desktop {
    pub fn panel(&self) -> Rect {
        rect(0, self.screen.h - PANEL_H, self.screen.w, PANEL_H)
    }
    pub fn app_buttons(&self) -> impl Iterator<Item = (Rect, (&'static str, &'static str))> {
        let y = self.panel().y;
        let mut x = 4;
        APPS.into_iter().map(move |app| {
            let r = rect(x, y + 4, text_width(app.0) + 20, PANEL_H - 8);
            x += r.w + 4;
            (r, app)
        })
    }
    pub fn power_button(&self) -> Rect {
        let w = text_width(SHUT_DOWN) + 20;
        rect(self.screen.w - w - 4, self.panel().y + 4, w, PANEL_H - 8)
    }

    /// Keep the clock right, and forget about shutting down after a while.
    pub fn tick(&mut self) {
        let now = read_text("/dev/clock").unwrap_or_default();
        // "2027-01-01 13:05:09": show hours and minutes
        let now = now.get(11..16).unwrap_or("");
        if now != self.clock {
            self.clock = now.into();
            self.redraw(self.panel());
        }
        if self.confirm_until != 0 && uptime_ms() > self.confirm_until {
            self.confirm_until = 0;
            self.redraw(self.panel());
        }
    }

    pub fn start(&self, program: &str) {
        if let Err(e) = spawn(program, "") {
            println!("desktop: cannot start {program}: {e:?}");
        }
    }

    pub fn panel_click(&mut self, x: i32, y: i32) {
        for (r, (_, program)) in self.app_buttons() {
            if r.contains(x, y) {
                self.start(program);
            }
        }
        if self.menu_button().contains(x, y) {
            self.open_menu();
        }
        if self.power_button().contains(x, y) {
            if self.confirm_until != 0 {
                self.done = true;
            }
            self.confirm_until = uptime_ms() + 3000;
            self.redraw(self.panel());
        }
    }

    pub fn draw_panel(&self, c: &mut Canvas) {
        let panel = self.panel();
        c.fill(panel, color::PAPER);
        c.fill(rect(panel.x, panel.y, panel.w, 1), color::LINE);
        for (r, (name, _)) in self.app_buttons() {
            c.button(r, name, false);
        }
        c.button(self.menu_button(), MENU, self.menu.is_some());
        let asking = self.confirm_until != 0;
        let power = self.power_button();
        c.button(power, if asking { CONFIRM } else { SHUT_DOWN }, asking);
        let clock = power.x - 16 - text_width(&self.clock);
        c.text(clock, panel.y + (PANEL_H - CH) / 2, &self.clock, color::INK);
    }
}
