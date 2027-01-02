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
    /// What is left without `hole`: above, below, left and right of it.
    pub fn without(&self, hole: Rect) -> [Rect; 4] {
        let hole = self.intersect(hole);
        if hole.is_empty() {
            return [*self, Rect::default(), Rect::default(), Rect::default()];
        }
        let (right, bottom) = (hole.x + hole.w, hole.y + hole.h);
        [
            rect(self.x, self.y, self.w, hole.y - self.y),
            rect(self.x, bottom, self.w, self.y + self.h - bottom),
            rect(self.x, hole.y, hole.x - self.x, hole.h),
            rect(right, hole.y, self.x + self.w - right, hole.h),
        ]
    }
    /// Where `Canvas::shadow` draws.
    pub fn shadow(&self) -> Rect {
        rect(self.x, self.y + SHADOW_DROP, self.w, self.h).grow(SHADOW)
    }
}

/// How wide `text` is when drawn at the font's own size. Each character adds to
/// it, whatever its neighbors are.
pub fn text_width(text: &str) -> i32 {
    text.chars().count() as i32 * CW
}

/// The largest radius for `Canvas::rounded`, in pixels
const MAX_RADIUS: usize = 16;

/// How far shadows reach, and how much lower than their rectangle they are
const SHADOW: i32 = 20;
const SHADOW_DROP: i32 = 6;
/// The strength of a shadow, 0 to 256, from `SHADOW` outside of an edge to as
/// much inside. A smooth step.
const FADE: [u32; 2 * SHADOW as usize + 1] = {
    let (mut fade, mut i, n) = ([0; 2 * SHADOW as usize + 1], 0, 2 * SHADOW as u32);
    while i <= n {
        fade[i as usize] = 256 * i * i * (3 * n - 2 * i) / (n * n * n);
        i += 1;
    }
    fade
};

/// Something to draw on. Nothing outside `clip` changes.
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    /// Pixels in a row
    w: i32,
    /// Pixels to each unit of the coordinates, in both directions
    scale: i32,
    pub clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], w: i32, h: i32) -> Self {
        Self::scaled(pixels, w, h, 1)
    }
    /// For dense screens: coordinates go to `w` x `h`, and `pixels` has
    /// `scale` times as many in each direction, for smooth curves and text.
    pub fn scaled(pixels: &'a mut [u32], w: i32, h: i32, scale: i32) -> Self {
        assert!(pixels.len() >= (w * h * scale * scale) as usize);
        Self { pixels, w: w * scale, scale, clip: rect(0, 0, w, h) }
    }
    pub fn scale(&self) -> i32 {
        self.scale
    }
    /// From coordinates to pixels
    fn physical(&self, r: Rect) -> Rect {
        let s = self.scale;
        rect(r.x * s, r.y * s, r.w * s, r.h * s)
    }
    /// Limit drawing further, never beyond the canvas.
    pub fn clipped(&mut self, r: Rect) -> Canvas<'_> {
        let clip = self.clip.intersect(r);
        Canvas { pixels: self.pixels, w: self.w, scale: self.scale, clip }
    }
    fn row(&mut self, y: i32, x: i32, w: i32) -> &mut [u32] {
        let at = (y * self.w + x) as usize;
        &mut self.pixels[at..at + w as usize]
    }
    pub fn fill(&mut self, r: Rect, color: u32) {
        let r = self.physical(r.intersect(self.clip));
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
    /// A rectangle with rounded corners and smooth edges. `alpha` is 0 to 255.
    /// With `border`, only a ring of that width is drawn.
    pub fn round(&mut self, r: Rect, radius: i32, color: u32, alpha: u32, border: Option<i32>) {
        let radius = radius.min(r.w / 2).min(r.h / 2).max(0) * self.scale;
        let border = border.map(|b| b * self.scale);
        let r = self.physical(r);
        let inner = border.map(|b| (Rect { x: r.x + b, y: r.y + b, w: r.w - 2 * b, h: r.h - 2 * b }, (radius - b).max(0)));
        let seen = r.intersect(self.physical(self.clip));
        for y in seen.y..seen.y + seen.h {
            for x in seen.x..seen.x + seen.w {
                let mut cover = coverage(r, radius, x, y);
                if let Some((hole, radius)) = inner {
                    cover = cover.saturating_sub(coverage(hole, radius, x, y));
                }
                if cover > 0 {
                    let at = (y * self.w + x) as usize;
                    self.pixels[at] = mix(self.pixels[at], color, alpha * cover / 16);
                }
            }
        }
    }
    pub fn glyph(&mut self, x: i32, y: i32, c: char, color: u32) {
        if self.scale > 1 {
            self.text_scaled(x, y, c.encode_utf8(&mut [0; 4]), color, 1);
            return;
        }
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
    /// Like `text_scaled`, in the smooth font. Characters take the same room.
    pub fn smooth_text(&mut self, mut x: i32, y: i32, text: &str, color: u32, size: i32) -> i32 {
        // The largest drawing of the font that fits a whole number of times
        let cell = size * self.scale;
        let drawn = [4, 2, 1].into_iter().find(|d| cell % d == 0).unwrap_or(1);
        let (width, times) = (CW * drawn, cell / drawn);
        let clip = self.physical(self.clip);
        for c in text.chars() {
            let glyph = font::smooth(c, width as usize);
            let (left, top) = (x * self.scale, y * self.scale);
            let seen = rect(left, top, width * times, 2 * width * times).intersect(clip);
            for py in seen.y..seen.y + seen.h {
                for px in seen.x..seen.x + seen.w {
                    let i = ((py - top) / times * width + (px - left) / times) as usize;
                    let cover = glyph[i / 2] >> (4 - i % 2 * 4) & 15;
                    if cover > 0 {
                        let at = (py * self.w + px) as usize;
                        self.pixels[at] = mix(self.pixels[at], color, cover as u32 * 17);
                    }
                }
            }
            x += CW * size;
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
    /// Copy a picture that has `at.w * scale()` pixels per row.
    /// # Safety
    /// `from` must be readable for `at.w * at.h * scale() * scale()` pixels.
    pub unsafe fn copy(&mut self, at: Rect, from: *const u32) {
        let r = self.physical(at.intersect(self.clip));
        let at = self.physical(at);
        for y in r.y..r.y + r.h {
            let src = from.add(((y - at.y) * at.w + r.x - at.x) as usize);
            // Another process may be writing these pixels right now; a torn
            // picture is the worst that can come of it.
            core::ptr::copy_nonoverlapping(src, self.row(y, r.x, r.w).as_mut_ptr(), r.w as usize);
        }
    }
    /// Draw a picture of `at.w * scale()` pixels per row over what is there.
    /// Pixels are 0xAARRGGBB.
    pub fn picture(&mut self, at: Rect, pixels: &[u32]) {
        let r = self.physical(at.intersect(self.clip));
        let at = self.physical(at);
        assert!(pixels.len() >= (at.w * at.h) as usize);
        for y in r.y..r.y + r.h {
            let from = &pixels[((y - at.y) * at.w + r.x - at.x) as usize..];
            for (to, &p) in self.row(y, r.x, r.w).iter_mut().zip(from) {
                *to = if p >> 24 == 255 { p & 0xFFFFFF } else { mix(*to, p, p >> 24) };
            }
        }
    }
    /// Copy a picture of `w` x `h` pixels to the top left of `at`. Where it is
    /// too small, its last column and row go on; what does not fit is left out.
    /// # Safety
    /// `from` must be readable for `w * h` pixels.
    pub unsafe fn copy_extended(&mut self, at: Rect, from: *const u32, w: i32, h: i32) {
        let r = self.physical(at.intersect(self.clip));
        let at = self.physical(at);
        for y in r.y..r.y + r.h {
            let line = from.add(((y - at.y).min(h - 1) * w) as usize);
            let (left, row) = (r.x - at.x, self.row(y, r.x, r.w));
            let n = (w - left).clamp(0, r.w);
            core::ptr::copy_nonoverlapping(line.add(left.min(w) as usize), row.as_mut_ptr(), n as usize);
            row[n as usize..].fill(*line.add(w as usize - 1));
        }
    }
    /// Copy a picture of `w` x `h` pixels to all of `to`, whatever its size.
    /// `alpha` is 0 to 256.
    /// # Safety
    /// `from` must be readable for `w * h` pixels.
    pub unsafe fn stretch(&mut self, to: Rect, from: *const u32, w: i32, h: i32, alpha: u32) {
        let r = self.physical(to.intersect(self.clip));
        let to = self.physical(to);
        // In 65536ths of a pixel
        let step = ((w as usize) << 16) / to.w.max(1) as usize;
        for y in r.y..r.y + r.h {
            let line = from.add(((y - to.y) * h / to.h * w) as usize);
            let mut x = (r.x - to.x) as usize * step;
            for p in self.row(y, r.x, r.w) {
                *p = blend(*p, *line.add(x >> 16), alpha);
                x += step;
            }
        }
    }
    /// Give what `draw` paints into `r` round corners with smooth edges.
    pub fn rounded(&mut self, r: Rect, radius: i32, draw: impl FnOnce(&mut Canvas)) {
        let radius = (radius.min(r.w / 2).min(r.h / 2).max(0) * self.scale).min(MAX_RADIUS as i32);
        let (outline, clip) = (self.physical(r), self.physical(self.clip));
        let (right, bottom) = (outline.x + outline.w - radius, outline.y + outline.h - radius);
        let corners = [(outline.x, outline.y), (right, outline.y), (outline.x, bottom), (right, bottom)]
            .map(|(x, y)| rect(x, y, radius, radius).intersect(clip));
        let mut saved = [[0; MAX_RADIUS * MAX_RADIUS]; 4];
        for (r, saved) in corners.iter().zip(&mut saved) {
            for (y, line) in (r.y..r.y + r.h).zip(saved.chunks_mut(MAX_RADIUS)) {
                line[..r.w as usize].copy_from_slice(self.row(y, r.x, r.w));
            }
        }
        draw(self);
        for (r, saved) in corners.iter().zip(&saved) {
            for (y, line) in (r.y..r.y + r.h).zip(saved.chunks(MAX_RADIUS)) {
                for ((x, p), &old) in (r.x..).zip(self.row(y, r.x, r.w)).zip(line) {
                    *p = blend(old, *p, coverage(outline, radius, x, y) * 16);
                }
            }
        }
    }
    /// The soft shadow of a rectangle with round corners. `strength` is 0 to
    /// 256. The rectangle itself, which will be drawn over it, stays as it is,
    /// apart from the corners.
    pub fn shadow(&mut self, r: Rect, radius: i32, strength: u32) {
        let s = self.scale;
        let seen = self.physical(r.shadow().intersect(self.clip));
        let (r, radius, drop) = (self.physical(r), radius * s, SHADOW_DROP * s);
        let fade = |at: i32, from: i32, length: i32| {
            let inside = (at - from).min(from + length - 1 - at);
            FADE[(inside / s + SHADOW).clamp(0, 2 * SHADOW) as usize]
        };
        // Here, all pixels of a row are equally dark.
        let middle = r.x + SHADOW * s..r.x + r.w - SHADOW * s;
        for y in seen.y..seen.y + seen.h {
            let strength = fade(y, r.y + drop, r.h) * strength >> 8;
            let corner = if y < r.y + radius || y >= r.y + r.h - radius { radius } else { 0 };
            let hole = if y < r.y || y >= r.y + r.h { 0..0 } else { r.x + corner..r.x + r.w - corner };
            let end = seen.x + seen.w;
            for part in [seen.x..end.min(hole.start), seen.x.max(hole.end)..end] {
                if part.is_empty() || strength == 0 {
                    continue;
                }
                let from = middle.start.clamp(part.start, part.end);
                let to = middle.end.clamp(from, part.end);
                let row = self.row(y, part.start, part.end - part.start);
                row[(from - part.start) as usize..(to - part.start) as usize].iter_mut().for_each(|p| *p = blend(*p, 0, strength));
                for x in (part.start..from).chain(to..part.end) {
                    let p = &mut row[(x - part.start) as usize];
                    *p = blend(*p, 0, fade(x, r.x, r.w) * strength >> 8);
                }
            }
        }
    }
    pub fn button(&mut self, r: Rect, label: &str, down: bool) {
        self.fill(r, if down { color::SELECTED } else { color::PANEL });
        self.frame(r, color::LINE);
        self.text(r.x + (r.w - text_width(label)) / 2, r.y + (r.h - CH) / 2, label, color::INK);
    }
}

/// How much of a pixel is inside a rounded rectangle, from 0 to 16.
fn coverage(r: Rect, radius: i32, x: i32, y: i32) -> u32 {
    if !r.contains(x, y) {
        return 0;
    }
    // Distances in eighths of a pixel, from the center of the corner's circle
    // to that of the pixel
    let from_center = |at: i32, from: i32, length: i32| {
        let p = (at - from) * 8 + 4;
        let (low, high) = (radius * 8, (length - radius) * 8);
        if p < low { Some(low - p) } else if p >= high { Some(p - high) } else { None }
    };
    let (Some(dx), Some(dy)) = (from_center(x, r.x, r.w), from_center(y, r.y, r.h)) else { return 16 };
    // Only pixels that the circle goes through need a closer look. Their
    // corners are less than 6 eighths away from the center.
    let distance = dx * dx + dy * dy;
    if distance > (radius * 8 + 6).pow(2) {
        return 0;
    }
    if distance < (radius * 8 - 6).max(0).pow(2) {
        return 16;
    }
    let mut inside = 0;
    for i in 0..4 {
        for j in 0..4 {
            let (sx, sy) = (x * 8 + 2 * i + 1 - r.x * 8, y * 8 + 2 * j + 1 - r.y * 8);
            let dx = (radius * 8 - sx).max(sx - (r.w - radius) * 8).max(0) as i64;
            let dy = (radius * 8 - sy).max(sy - (r.h - radius) * 8).max(0) as i64;
            inside += (dx * dx + dy * dy <= (radius as i64 * 8).pow(2)) as u32;
        }
    }
    inside
}

/// Like `mix`, but faster: `alpha` is 0 to 256, and the result may be off a little.
fn blend(a: u32, b: u32, alpha: u32) -> u32 {
    const RED_BLUE: u32 = 0xFF00FF;
    // a * (256 - alpha) + b * alpha, for two channels at a time. The difference
    // may wrap around, the sum does so again.
    let sum = |a: u32, b: u32| (a << 8).wrapping_add(b.wrapping_sub(a).wrapping_mul(alpha));
    let red_blue = sum(a & RED_BLUE, b & RED_BLUE) >> 8 & RED_BLUE;
    let green = sum(a >> 8 & 0xFF, b >> 8 & 0xFF) & 0xFF00;
    red_blue | green
}

/// The color `alpha` / 255 of the way from `a` to `b`
pub fn mix(a: u32, b: u32, alpha: u32) -> u32 {
    let alpha = alpha.min(255);
    let channel = |shift: u32| {
        let (a, b) = (a >> shift & 0xFF, b >> shift & 0xFF);
        (a * (255 - alpha) + b * alpha + 127) / 255 << shift
    };
    channel(16) | channel(8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: i32 = 60;

    fn drawn(draw: impl FnOnce(&mut Canvas)) -> [u32; (W * W) as usize] {
        let mut pixels = [7; (W * W) as usize];
        draw(&mut Canvas::new(&mut pixels, W, W));
        pixels
    }

    #[test]
    fn without_covers_the_rest_once() {
        let area = rect(2, 3, 10, 8);
        for hole in [rect(4, 5, 3, 2), rect(0, 0, 5, 5), rect(0, 0, 50, 50), rect(3, 3, 2, 8), rect(30, 0, 5, 5)] {
            for y in 0..20 {
                for x in 0..20 {
                    let times = area.without(hole).iter().filter(|r| r.contains(x, y)).count();
                    assert_eq!(times, (area.contains(x, y) && !hole.contains(x, y)) as usize, "{hole:?} {x} {y}");
                }
            }
        }
    }
    #[test]
    fn small_pictures_go_on() {
        let pixels = drawn(|c| unsafe { c.clipped(rect(0, 0, 14, 14)).copy_extended(rect(10, 10, 5, 5), [1, 2, 3, 4].as_ptr(), 2, 2) });
        let line = |y: usize| &pixels[y * W as usize + 9..][..6];
        assert_eq!(line(10), [7, 1, 2, 2, 2, 7]);
        assert_eq!(line(13), [7, 3, 4, 4, 4, 7]);
        // Only a part that is beyond the picture
        let pixels = drawn(|c| unsafe { c.clipped(rect(13, 13, 1, 1)).copy_extended(rect(10, 10, 5, 5), [1, 2, 3, 4].as_ptr(), 2, 2) });
        assert_eq!(pixels.iter().filter(|&&p| p == 4).count(), 1);
    }
    #[test]
    fn pictures_stretch() {
        let pixels = drawn(|c| unsafe { c.stretch(rect(-2, 0, 8, 4), [1, 2, 3, 4].as_ptr(), 2, 2, 256) });
        assert_eq!(pixels[..7], [1, 1, 2, 2, 2, 2, 7]);
        assert_eq!(pixels[3 * W as usize..][..7], [3, 3, 4, 4, 4, 4, 7]);
    }
    #[test]
    fn blending_is_close_to_mixing() {
        for (a, b) in [(0xFFFFFF, 0), (0, 0xFFFFFF), (0x12FE80, 0xFE0181), (0x808080, 0x808080)] {
            assert_eq!([blend(a, b, 0), blend(a, b, 256)], [a, b]);
            for alpha in 0..256 {
                let (fast, good) = (blend(a, b, alpha), mix(a, b, alpha * 255 / 256));
                assert!([0, 8, 16].iter().all(|s| (fast >> s & 0xFF).abs_diff(good >> s & 0xFF) <= 2), "{a:x} {b:x} {alpha}");
            }
        }
    }
    #[test]
    fn coverage_counts_what_is_inside() {
        for radius in [0, 1, 2, 3, 6, 10, 16] {
            for (x, y) in (0..radius).flat_map(|y| (0..radius).map(move |x| (x, y))) {
                let samples = (0..16).filter(|i| {
                    let (dx, dy) = (radius * 8 - x * 8 - i % 4 * 2 - 1, radius * 8 - y * 8 - i / 4 * 2 - 1);
                    dx * dx + dy * dy <= radius * radius * 64
                });
                assert_eq!(coverage(rect(5, 5, 40, 40), radius, 5 + x, 5 + y), samples.count() as u32, "{radius} {x} {y}");
            }
        }
    }
    #[test]
    fn corners_and_shadows_stay_in_place() {
        let r = rect(24, 20, 20, 20);
        let pixels = drawn(|c| c.rounded(r, 6, |c| c.fill(r, 9)));
        let at = |x: i32, y: i32| pixels[(y * W + x) as usize];
        assert_eq!([at(24, 20), at(43, 39), at(34, 20), at(24, 30), at(30, 26)], [7, 7, 9, 9, 9]);
        let pixels = drawn(|c| {
            c.fill(rect(0, 0, W, W), 0xFFFFFF);
            c.shadow(r, 6, 256)
        });
        for (i, &p) in pixels.iter().enumerate() {
            let (x, y) = (i as i32 % W, i as i32 / W);
            let inside = rect(r.x, r.y + 6, r.w, r.h - 12).contains(x, y) || rect(r.x + 6, r.y, r.w - 12, r.h).contains(x, y);
            assert!(!inside && r.shadow().contains(x, y) || p == 0xFFFFFF, "{x} {y}");
        }
        let pixel = |x: i32, y: i32| pixels[(y * W + x) as usize];
        assert!(pixel(34, 41) < pixel(34, 50) && pixel(34, 50) < 0xFFFFFF);
    }
}
