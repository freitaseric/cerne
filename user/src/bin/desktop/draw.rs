//! Putting the picture together.
use super::{
    windows::{Grab, Window, TITLE_H},
    Desktop,
};
use user::gui::shape;
use user::ui::{color, rect, Canvas, Rect, STRONG};

/// Of the windows' corners
pub const RADIUS: i32 = 10;
/// How strong shadows are, 0 to 256: that of the window with the keyboard, and others
const SHADOW: u32 = 130;
const FAINT_SHADOW: u32 = 70;

const ACTIVE_BAR: u32 = color::PANEL;
const BAR: u32 = 0xF0EDE7;
/// Close, minimize and zoom
const BUTTONS: [u32; 3] = [0xFF5F57, 0xFEBC2E, 0x28C840];
/// One that does nothing, or is not in the window with the keyboard
const NO_BUTTON: u32 = 0xC9C4BA;
const BUTTON_SIZE: i32 = 12;

// What the pointer looks like: # black, . white
const ARROW: [&str; 16] = [
    "#", "##", "#.#", "#..#", "#...#", "#....#", "#.....#", "#......#", "#.......#", "#........#", "#.....#####",
    "#..#..#", "#.# #..#", "##  #..#", "#    #..#", "     ##",
];
const TEXT: [&str; 16] = [
    "... ...",
    ".##.##.",
    "...#...",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "  .#.",
    "...#...",
    ".##.##.",
    "... ...",
];
const HAND: [&str; 16] = [
    "     ##",
    "    #..#",
    "    #..#",
    "    #..#",
    "    #..###",
    "    #..#..###",
    "    #..#..#..#",
    " ## #..#..#..##",
    "#..##........#.#",
    "#...#..........#",
    " #.............#",
    "  #............#",
    "  #...........#",
    "   #..........#",
    "   #.........#",
    "    #########",
];
/// Turned for up and down
const ACROSS: [&str; 7] = [
    "   ..     ..",
    "  .#.     .#.",
    " .##.......##.",
    ".#############.",
    " .##.......##.",
    "  .#.     .#.",
    "   ..     ..",
];
/// Mirrored for the other direction
const DIAGONAL: [&str; 13] = [
    ".......",
    ".#####.",
    ".####..",
    ".####..",
    ".#####..",
    ".#..###..",
    ".....###.....",
    "    ..###..#.",
    "     ..#####.",
    "      ..####.",
    "      ..####.",
    "      .#####.",
    "      .......",
];
/// The largest of them, in both directions
const POINTER_SIZE: i32 = 16;

/// The picture, and which of its pixels is at the pointer's position
fn pointer_picture(shape: u64) -> (&'static [&'static str], i32, i32) {
    match shape {
        shape::TEXT => (&TEXT, 3, 8),
        shape::HAND => (&HAND, 5, 0),
        shape::RESIZE_X => (&ACROSS, 7, 3),
        shape::RESIZE_Y => (&ACROSS, 3, 7),
        shape::RESIZE_DOWN | shape::RESIZE_UP => (&DIAGONAL, 6, 6),
        _ => (&ARROW, 0, 0),
    }
}

/// The title bar of a window, at `at`. `hover`: the pointer is over its buttons.
pub fn draw_bar(w: &Window, c: &mut Canvas, at: Rect, active: bool, hover: bool) {
    if at.is_empty() {
        return;
    }
    c.fill(at, if active { ACTIVE_BAR } else { BAR });
    for (i, (b, color)) in w.buttons().iter().zip(BUTTONS).enumerate() {
        let works = i < 2 || w.resizable();
        let (x, y) = (b.x - w.at.x + at.x + (b.w - BUTTON_SIZE) / 2, at.y + (at.h - BUTTON_SIZE) / 2);
        let color = if works && (active || hover) { color } else { NO_BUTTON };
        c.round(rect(x, y, BUTTON_SIZE, BUTTON_SIZE), BUTTON_SIZE / 2, color, 255, None);
        if !works || !hover {
            continue;
        }
        let mut dot = |x: i32, y: i32, w: i32, h: i32| c.fill(rect(x, y, w, h), 0x4D2A10);
        match i {
            0 => (3..8).for_each(|i| {
                dot(x + i, y + i, 2, 2);
                dot(x + 10 - i, y + i, 2, 2);
            }),
            _ => {
                dot(x + 3, y + 5, 6, 2);
                if i == 2 {
                    dot(x + 5, y + 3, 2, 6);
                }
            }
        }
    }
    // In the middle, unless the buttons are in the way
    let left = at.x + w.buttons()[2].x + 24 - w.at.x;
    let room = rect(left, at.y, at.x + at.w - left - 8, at.h);
    let wide = STRONG.width(&w.title).min(room.w);
    let x = (at.x + (at.w - wide) / 2).clamp(left, room.x + room.w.max(0) - wide.max(0));
    c.label(rect(x, at.y, wide, at.h), &w.title, &STRONG, if active { color::INK } else { color::FAINT });
}

impl Window {
    fn draw(&self, c: &mut Canvas, active: bool, hover: bool) {
        let (at, alpha) = match &self.motion {
            Some(m) => m.now,
            None => (self.outer(), 256),
        };
        // A window that one can see through has no shadow behind its corners.
        let radius = if alpha < 256 { 0 } else { RADIUS };
        c.shadow(at, radius, if active { SHADOW } else { FAINT_SHADOW } * alpha / 256);
        let (title, (w, h)) = (self.title_height(), self.size);
        let pixels = self.pixels as *const u32;
        c.rounded(at, RADIUS, |c| match self.motion.as_ref().and_then(|m| m.bar.as_ref()) {
            Some(bar) => {
                let (top, rest) = (rect(at.x, at.y, at.w, at.h * title / (title + h)), at.y + at.h);
                unsafe {
                    c.stretch(top, bar.as_ptr(), bar.len() as i32 / title.max(1), title, alpha);
                    c.stretch(rect(at.x, top.y + top.h, at.w, rest - top.y - top.h), pixels, w, h, alpha);
                }
            }
            None => {
                draw_bar(self, c, rect(at.x, at.y, at.w, title), active, hover);
                unsafe { c.copy_extended(rect(at.x, at.y + title, at.w, at.h - title), pixels, w, h) };
            }
        });
    }
    /// The part of it that hides everything behind
    fn solid(&self) -> Rect {
        match &self.motion {
            Some(m) if m.bar.is_some() => Rect::default(),
            Some(m) => rect(m.now.0.x, m.now.0.y + RADIUS, m.now.0.w, m.now.0.h - 2 * RADIUS),
            None => rect(self.outer().x, self.outer().y + RADIUS, self.outer().w, self.outer().h - 2 * RADIUS),
        }
    }
}

impl Desktop {
    pub fn pointer_area(&self) -> Rect {
        let (_, x, y) = pointer_picture(self.pointer_shape);
        rect(self.pointer.0 - x, self.pointer.1 - y, POINTER_SIZE, POINTER_SIZE)
    }
    /// Change the pointer's shape, and the buttons of the window under it.
    pub fn update_looks(&mut self) {
        let (shape, hovered) = self.pointer_looks();
        if shape != self.pointer_shape {
            self.redraw(self.pointer_area());
            self.pointer_shape = shape;
            self.redraw(self.pointer_area());
        }
        let old = core::mem::replace(&mut self.hovered, hovered);
        if old != hovered {
            for id in [old, hovered].into_iter().flatten() {
                if let Some(w) = self.windows.iter().find(|w| w.id == id) {
                    self.redraw(rect(w.outer().x, w.outer().y, 80, TITLE_H));
                }
            }
        }
    }

    /// Parts that overlap become one. Others stay apart, so that little is drawn.
    pub fn redraw(&mut self, r: Rect) {
        let mut r = r.intersect(self.screen);
        if r.is_empty() {
            return;
        }
        while let Some(i) = self.damage.iter().position(|d| !d.intersect(r).is_empty()) {
            r = r.union(self.damage.swap_remove(i));
        }
        self.damage.push(r);
    }

    /// The background and some windows, bottom to top, within `c.clip`. What a
    /// window hides is not drawn.
    fn draw_windows(&self, c: &mut Canvas, windows: &[Window]) {
        let area = c.clip;
        if area.is_empty() {
            return;
        }
        let Some((w, others)) = windows.split_last() else {
            for y in area.y..area.y + area.h {
                // From a dark green at the top to a lighter one
                let t = (y * 64 / self.screen.h) as u32;
                c.fill(rect(area.x, y, area.w, 1), (0x12 + t / 3) << 16 | (0x3A + t) << 8 | (0x36 + t * 2 / 3));
            }
            return;
        };
        for part in area.without(w.solid()) {
            self.draw_windows(&mut c.clipped(part), others);
        }
        if let (Some(r), Some(Grab::Move(id, ..))) = (self.target, self.grab) {
            // Where the window will go, right behind it
            if id == w.id {
                let r = r.grow(-6);
                c.rounded(r, RADIUS, |c| unsafe { c.stretch(r, &0xFFFFFF, 1, 1, 90) });
            }
        }
        if !w.area().intersect(area).is_empty() {
            w.draw(c, self.keyboard == Some(w.id), self.hovered == Some(w.id));
        }
    }

    pub fn render(&mut self) {
        let mut back = core::mem::take(&mut self.back);
        for area in core::mem::take(&mut self.damage) {
            self.render_part(&mut back, area);
        }
        self.back = back;
    }

    fn render_part(&self, back: &mut [u32], area: Rect) {
        let mut whole = Canvas::new(back, self.screen.w, self.screen.h);
        let c = &mut whole.clipped(area);
        self.draw_windows(c, &self.windows);
        if let Some(w) = &self.ghost {
            w.draw(c, false, false);
        }
        self.draw_bar(c);
        self.draw_dock(c);
        self.draw_menu(c);

        let (picture, ..) = pointer_picture(self.pointer_shape);
        let at = self.pointer_area();
        for (x, y) in (0..POINTER_SIZE).flat_map(|y| (0..POINTER_SIZE).map(move |x| (x, y))) {
            let (row, column) = match self.pointer_shape {
                shape::RESIZE_Y => (x, y),
                shape::RESIZE_UP => (y, picture.len() as i32 - 1 - x),
                _ => (y, x),
            };
            let ink = match picture.get(row as usize).and_then(|line| line.as_bytes().get(column as usize)) {
                Some(b'#') => 0,
                Some(b'.') => 0xFFFFFF,
                _ => continue,
            };
            c.fill(rect(at.x + x, at.y + y, 1, 1), ink);
        }

        for y in area.y..area.y + area.h {
            let row = &back[(y * self.screen.w + area.x) as usize..][..area.w as usize];
            unsafe {
                let to = self.memory.add(y as usize * self.stride + area.x as usize);
                core::ptr::copy_nonoverlapping(row.as_ptr(), to, row.len());
            }
        }
    }
}
