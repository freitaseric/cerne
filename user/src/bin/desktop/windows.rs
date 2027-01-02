//! Windows: opening and closing them, their order, and the mouse on them.
use super::Desktop;
use alloc::string::String;
use user::ui::{rect, Event, Rect};
use user::*;

pub const TITLE_H: i32 = 24;
const MAX_WINDOWS: usize = 32;
/// The options for windows that this desktop knows
const OPTIONS: u64 = gui::HOVER;
/// What `Event::Hover` says when the pointer is not over the window
const OUTSIDE: (i16, i16) = (-1, -1);

pub struct Window {
    pub id: u64,
    pub pid: u64,
    pub title: String,
    /// The program's part, without title bar
    pub at: Rect,
    pub pixels: *mut u8,
    pub events: u64,
    pub options: u64,
    /// Where the pointer was last: in `Event::Hover`, and really. Another event
    /// is due when the program has read the last one.
    hover_sent: (i16, i16),
    hover: (i16, i16),
    hover_unread: bool,
}

impl Window {
    pub fn outer(&self) -> Rect {
        rect(self.at.x - 1, self.at.y - TITLE_H, self.at.w + 2, self.at.h + TITLE_H + 1)
    }
    pub fn close_button(&self) -> Rect {
        rect(self.at.x + self.at.w - TITLE_H, self.at.y - TITLE_H, TITLE_H, TITLE_H)
    }
    /// False if the program does not keep up.
    pub fn send(&self, e: Event) -> bool {
        try_write(self.events, &e.to_bytes()) != Err(Errno::Full)
    }
    fn hover(&mut self, at: (i16, i16)) {
        self.hover = at;
        if self.options & gui::HOVER == 0 || self.hover_unread || at == self.hover_sent {
            return;
        }
        if self.send(Event::Hover { x: at.0, y: at.1 }) {
            (self.hover_sent, self.hover_unread) = (at, true);
        }
    }
    /// The program has read the last `Hover`.
    pub fn next_hover(&mut self) {
        self.hover_unread = false;
        self.hover(self.hover);
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { unmap_memory(self.pixels) };
        let _ = close(self.events);
    }
}

#[derive(Clone, Copy)]
pub enum Grab {
    /// Window id, and the pointer's position relative to the window
    Move(u64, i32, i32),
    /// The program receives the motion.
    Inside(u64),
}

impl Desktop {
    /// The window that has the keyboard
    pub fn focused(&self) -> Option<&Window> {
        self.windows.last()
    }

    pub fn open_window(&mut self, m: &Message, title: String) -> Result<u64> {
        let ([w, h, options], [memory, events]) = (m.args, m.handles);
        if w == 0 || h == 0 || w > gui::MAX_WIDTH || h > gui::MAX_HEIGHT || events == NO_HANDLE || options & !OPTIONS != 0 {
            return Err(Errno::Invalid);
        }
        if self.windows.len() >= MAX_WINDOWS {
            return Err(Errno::Quota);
        }
        // Only a pipe accepts an event; anything else is refused here.
        try_write(events, &Event::Focus(true).to_bytes())?;
        let pixels = map_memory(memory, w * h * 4)?;
        let (w, h) = (w as i32, h as i32);
        // The first of a few staggered places that no other window is in
        let (right, bottom) = (self.screen.w - w - 1, self.panel().y - h - 1);
        let place = |i: i32| ((60 + i * 56).min(right).max(1), (50 + i * 28).min(bottom).max(TITLE_H));
        let free = |&(x, y): &(i32, i32)| !self.windows.iter().any(|w| (w.at.x, w.at.y) == (x, y));
        let (x, y) = (0..8).map(place).find(free).unwrap_or(place(0));
        if let Some(old) = self.windows.last() {
            old.send(Event::Focus(false));
            let outer = old.outer();
            self.redraw(outer);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.windows.push(Window {
            id, pid: m.sender, title, at: rect(x, y, w, h), pixels, events, options,
            hover_sent: OUTSIDE, hover: OUTSIDE, hover_unread: false,
        });
        self.redraw(self.windows.last().unwrap().outer());
        self.redraw(self.panel());
        Ok(id)
    }

    pub fn remove(&mut self, id: u64) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        let was_top = i + 1 == self.windows.len();
        let outer = self.windows.remove(i).outer();
        self.redraw(outer);
        if let (true, Some(top)) = (was_top, self.windows.last()) {
            top.send(Event::Focus(true));
            let outer = top.outer();
            self.redraw(outer);
        }
    }

    pub fn raise(&mut self, id: u64) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        if i + 1 == self.windows.len() {
            return;
        }
        let old = self.windows.last().unwrap();
        old.send(Event::Focus(false));
        let outer = old.outer();
        self.redraw(outer);
        let w = self.windows.remove(i);
        w.send(Event::Focus(true));
        self.redraw(w.outer());
        self.windows.push(w);
    }

    pub fn ask_to_close(&mut self, id: u64) {
        let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
        if !w.send(Event::Close) {
            // It has not looked at its events for a long time.
            println!("desktop: ending {} (pid {}), which does not respond", w.title, w.pid);
            let _ = kill(w.pid);
        }
    }

    pub fn drag(&mut self, grab: Grab, x: i32, y: i32, button: bool) {
        match grab {
            Grab::Move(id, dx, dy) => {
                let bottom = self.panel().y;
                let width = self.screen.w;
                let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
                let old = w.outer();
                // Keep a part of the title bar within reach.
                w.at.x = (x - dx).clamp(60 - w.at.w, width - 60);
                w.at.y = (y - dy).clamp(TITLE_H, bottom);
                let new = w.outer();
                if new != old {
                    self.redraw(old);
                    self.redraw(new);
                }
            }
            Grab::Inside(id) => {
                let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
                let (x, y) = ((x - w.at.x) as i16, (y - w.at.y) as i16);
                w.send(if button { Event::Drag { x, y } } else { Event::Up { x, y } });
            }
        }
    }

    /// The topmost window at a position, if it is not under the panel or the menu
    fn window_at(&self, x: i32, y: i32) -> Option<&Window> {
        if self.panel().contains(x, y) || self.menu_area().contains(x, y) {
            return None;
        }
        self.windows.iter().rev().find(|w| w.outer().contains(x, y))
    }

    pub fn hover(&mut self, x: i32, y: i32) {
        let over = self.window_at(x, y).filter(|w| w.at.contains(x, y)).map(|w| w.id);
        for w in &mut self.windows {
            w.hover(if Some(w.id) == over { ((x - w.at.x) as i16, (y - w.at.y) as i16) } else { OUTSIDE });
        }
    }

    pub fn window_click(&mut self, x: i32, y: i32) {
        let Some(w) = self.window_at(x, y) else { return };
        let (id, at, close) = (w.id, w.at, w.close_button());
        self.raise(id);
        if close.contains(x, y) {
            self.ask_to_close(id);
        } else if at.contains(x, y) {
            self.grab = Some(Grab::Inside(id));
            let w = self.windows.last_mut().unwrap();
            // A position from before the click must not arrive after it.
            w.hover = w.hover_sent;
            w.send(Event::Down { x: (x - at.x) as i16, y: (y - at.y) as i16 });
        } else {
            self.grab = Some(Grab::Move(id, x - at.x, y - at.y));
        }
    }

    pub fn window_right_click(&mut self, x: i32, y: i32) {
        let Some(w) = self.window_at(x, y).filter(|w| w.at.contains(x, y)) else { return };
        let (id, at) = (w.id, w.at);
        self.raise(id);
        self.windows.last().unwrap().send(Event::RightDown { x: (x - at.x) as i16, y: (y - at.y) as i16 });
    }
}
