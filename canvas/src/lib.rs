//! Drawing into a block of pixels, in software. Used by every program with a
//! window, on Cerne and elsewhere.
#![no_std]

pub use font::{HEIGHT as FONT_H, WIDTH as FONT_W};

pub const CW: i32 = FONT_W as i32;
pub const CH: i32 = FONT_H as i32;

pub mod color {
    pub const PAPER: u32 = 0xF7F5F0;
    pub const INK: u32 = 0x23272E;
    pub const FAINT: u32 = 0x8A8F98;
    pub const PANEL: u32 = 0xE4E0D8;
    pub const LINE: u32 = 0xB9B4AA;
    pub const ACCENT: u32 = 0x1F6F5C;
    pub const SELECTED: u32 = 0xCFE5DE;
    pub const DANGER: u32 = 0xB3402E;
    pub const NIGHT: u32 = 0x1B1F24;
    pub const GLOW: u32 = 0xD6DEE0;
}

/// Key codes: PC/AT set 1, with 0x80 added for the extended group.
pub mod key {
    pub const ESC: u16 = 0x01;
    pub const BACKSPACE: u16 = 0x0E;
    pub const TAB: u16 = 0x0F;
    pub const ENTER: u16 = 0x1C;
    pub const HOME: u16 = 0xC7;
    pub const UP: u16 = 0xC8;
    pub const PAGE_UP: u16 = 0xC9;
    pub const LEFT: u16 = 0xCB;
    pub const RIGHT: u16 = 0xCD;
    pub const END: u16 = 0xCF;
    pub const DOWN: u16 = 0xD0;
    pub const PAGE_DOWN: u16 = 0xD1;
    pub const DELETE: u16 = 0xD3;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
pub const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn intersect(&self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = ((self.x + self.w).min(o.x + o.w), (self.y + self.h).min(o.y + o.h));
        // All zero when they do not meet: a strip without width, but at some
        // place past the edge, would trip up the drawing functions.
        if r <= x || b <= y {
            return Rect::default();
        }
        rect(x, y, r - x, b - y)
    }
    /// The smallest rectangle around both.
    pub fn union(&self, o: Rect) -> Rect {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return *self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        rect(x, y, (self.x + self.w).max(o.x + o.w) - x, (self.y + self.h).max(o.y + o.h) - y)
    }
    pub fn grow(&self, by: i32) -> Rect {
        rect(self.x - by, self.y - by, self.w + 2 * by, self.h + 2 * by)
    }
}

/// Something to draw on. Nothing outside `clip` changes.
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    w: i32,
    pub clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], w: i32, h: i32) -> Self {
        assert!(pixels.len() >= (w * h) as usize);
        Self { pixels, w, clip: rect(0, 0, w, h) }
    }
    /// Limit drawing further, never beyond the canvas.
    pub fn clipped(&mut self, r: Rect) -> Canvas<'_> {
        let clip = self.clip.intersect(r);
        Canvas { pixels: self.pixels, w: self.w, clip }
    }
    fn row(&mut self, y: i32, x: i32, w: i32) -> &mut [u32] {
        let at = (y * self.w + x) as usize;
        &mut self.pixels[at..at + w as usize]
    }
    pub fn fill(&mut self, r: Rect, color: u32) {
        let r = r.intersect(self.clip);
        for y in r.y..r.y + r.h {
            self.row(y, r.x, r.w).fill(color);
        }
    }
    pub fn frame(&mut self, r: Rect, color: u32) {
        self.fill(rect(r.x, r.y, r.w, 1), color);
        self.fill(rect(r.x, r.y + r.h - 1, r.w, 1), color);
        self.fill(rect(r.x, r.y, 1, r.h), color);
        self.fill(rect(r.x + r.w - 1, r.y, 1, r.h), color);
    }
    pub fn glyph(&mut self, x: i32, y: i32, c: char, color: u32) {
        let clip = self.clip;
        for (dy, bits) in font::glyph(c).iter().enumerate() {
            for dx in 0..CW {
                if bits >> (7 - dx) & 1 != 0 && clip.contains(x + dx, y + dy as i32) {
                    self.pixels[((y + dy as i32) * self.w + x + dx) as usize] = color;
                }
            }
        }
    }
    /// Text in a multiple of the font's size.
    pub fn text_scaled(&mut self, mut x: i32, y: i32, text: &str, color: u32, scale: i32) -> i32 {
        for c in text.chars() {
            for (dy, bits) in font::glyph(c).iter().enumerate() {
                for dx in (0..CW).filter(|dx| bits >> (7 - dx) & 1 != 0) {
                    self.fill(rect(x + dx * scale, y + dy as i32 * scale, scale, scale), color);
                }
            }
            x += CW * scale;
        }
        x
    }
    /// Returns where the text ends.
    pub fn text(&mut self, mut x: i32, y: i32, text: &str, color: u32) -> i32 {
        for c in text.chars() {
            self.glyph(x, y, c, color);
            x += CW;
        }
        x
    }
    /// Copy a picture of `w` pixels per row.
    /// # Safety
    /// `from` must be readable for `w * h` pixels.
    pub unsafe fn copy(&mut self, at: Rect, from: *const u32) {
        let r = at.intersect(self.clip);
        for y in r.y..r.y + r.h {
            let src = from.add(((y - at.y) * at.w + r.x - at.x) as usize);
            // Another process may be writing these pixels right now; a torn
            // picture is the worst that can come of it.
            core::ptr::copy_nonoverlapping(src, self.row(y, r.x, r.w).as_mut_ptr(), r.w as usize);
        }
    }
    pub fn button(&mut self, r: Rect, label: &str, down: bool) {
        self.fill(r, if down { color::SELECTED } else { color::PANEL });
        self.frame(r, color::LINE);
        let w = label.chars().count() as i32 * CW;
        self.text(r.x + (r.w - w) / 2, r.y + (r.h - CH) / 2, label, color::INK);
    }
}
