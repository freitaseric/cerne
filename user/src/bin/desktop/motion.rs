//! Short animations of windows. They only change what is drawn: everything
//! else, such as clicks, goes by where the window will be in the end.
use super::{draw::draw_bar, windows::Window, Desktop};
use alloc::{vec, vec::Vec};
use user::ui::{rect, Canvas, Rect};
use user::*;

/// How long they take, and the time between two pictures
const DURATION_MS: u64 = 160;
const FRAME_MS: u64 = 12;
/// A larger window disappears at once, because it is kept until the end.
const MAX_GHOST: i32 = 1 << 20;

pub struct Motion {
    start: u64,
    /// Places of the whole window, each with its opacity from 0 to 256
    from: (Rect, u32),
    to: (Rect, u32),
    /// Where it is drawn now
    pub now: (Rect, u32),
    /// The title bar as a picture, if the window is stretched like one.
    /// Otherwise its content keeps its size.
    pub bar: Option<Vec<u32>>,
}

/// A bit smaller, with the same center
fn shrunk(r: Rect) -> Rect {
    rect(r.x + r.w / 24, r.y + r.h / 24, r.w - r.w / 12, r.h - r.h / 12)
}

impl Window {
    /// Go from one place to another with a stretched picture.
    fn stretch(&mut self, from: (Rect, u32), to: (Rect, u32)) {
        let at = rect(0, 0, self.size.0, self.title_height());
        let mut bar = vec![0; (at.w * at.h) as usize];
        draw_bar(self, &mut Canvas::new(&mut bar, at.w, at.h), at, true, false);
        self.motion = Some(Motion { start: uptime_ms(), from, to, now: from, bar: Some(bar) });
    }
    pub fn appear(&mut self) {
        self.stretch((shrunk(self.outer()), 0), (self.outer(), 256));
    }
    pub fn shrink_to(&mut self, place: Rect) {
        self.stretch((self.outer(), 256), (place, 0));
    }
    pub fn grow_from(&mut self, place: Rect) {
        self.stretch((place, 0), (self.outer(), 256));
    }
    /// From `old` to where the window is now
    pub fn slide(&mut self, old: Rect) {
        self.motion = Some(Motion { start: uptime_ms(), from: (old, 256), to: (self.outer(), 256), now: (old, 256), bar: None });
    }
    /// Draw it a bit further. False once the motion is over.
    fn advance(&mut self, now: u64) -> bool {
        let Some(m) = &mut self.motion else { return true };
        let passed = now - m.start;
        if passed >= DURATION_MS {
            self.motion = None;
            return false;
        }
        // Fast at first, then slower
        let left = (256 - passed * 256 / DURATION_MS) as i32;
        let part = 256 - left * left / 256;
        let between = |a: i32, b: i32| a + (b - a) * part / 256;
        let ((a, a_alpha), (b, b_alpha)) = (m.from, m.to);
        let place = rect(between(a.x, b.x), between(a.y, b.y), between(a.w, b.w), between(a.h, b.h));
        m.now = (place, between(a_alpha as i32, b_alpha as i32) as u32);
        true
    }
}

impl Desktop {
    pub fn is_moving(&self) -> bool {
        self.ghost.is_some() || self.windows.iter().any(|w| w.motion.is_some())
    }
    /// How long the desktop may wait for something to happen
    pub fn patience(&self) -> u64 {
        if self.is_moving() { self.next_frame.saturating_sub(uptime_ms()) } else { 500 }
    }
    pub fn animate(&mut self) {
        let now = uptime_ms();
        if !self.is_moving() || now < self.next_frame {
            return;
        }
        self.next_frame = now + FRAME_MS;
        for i in 0..self.windows.len() {
            if self.windows[i].motion.is_some() {
                self.redraw(self.windows[i].area());
                self.windows[i].advance(now);
                self.redraw(self.windows[i].area());
            }
        }
        if let Some(mut ghost) = self.ghost.take() {
            self.redraw(ghost.area());
            if ghost.advance(now) {
                self.redraw(ghost.area());
                self.ghost = Some(ghost);
            }
        }
    }
    /// Let a window that has been closed fade away.
    pub fn fade_out(&mut self, mut w: Window) {
        if w.size.0 * w.size.1 > MAX_GHOST {
            return;
        }
        w.stretch((w.outer(), 256), (shrunk(w.outer()), 0));
        if let Some(old) = self.ghost.replace(w) {
            self.redraw(old.area());
        }
    }
}
