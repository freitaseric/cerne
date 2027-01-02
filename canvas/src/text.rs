//! Measuring and drawing text. Positions inside of a line are kept in 64ths of
//! a unit, and letters are drawn at quarters of a pixel, so that the spaces
//! between them are even.
use crate::{blend, raster, raster::ONE, rect, Canvas, Rect};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use font::{Face, Step, EM};

/// What text looks like. All sizes are possible; these are the usual ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Style {
    pub face: Face,
    pub size: i32,
    /// From one line to the next
    pub line: i32,
}

pub const BODY: Style = Style { face: Face::Regular, size: 13, line: 16 };
/// For what matters in the middle of other text: names, the main button
pub const STRONG: Style = Style { face: Face::Semibold, ..BODY };
pub const CAPTION: Style = Style { face: Face::Regular, size: 11, line: 14 };
/// Above a group
pub const HEADING: Style = Style { face: Face::Semibold, size: 15, line: 20 };
/// Above a page
pub const TITLE: Style = Style { face: Face::Semibold, size: 22, line: 28 };
/// Every character is 8 wide.
pub const MONO: Style = Style { face: Face::Mono, size: 13, line: 16 };

/// A tab goes on to the next multiple of this.
const TAB: i64 = 32 * 64;
const ELLIPSIS: &str = "…";

impl Default for Style {
    fn default() -> Self {
        BODY
    }
}
impl Style {
    /// Each character with its place in the text, its glyph, where it begins,
    /// and where it ends
    fn letters<'a>(&self, text: &'a str) -> impl Iterator<Item = (usize, char, u8, i64, i64)> + 'a {
        let style = *self;
        let (mut x, mut last) = (0i64, None);
        let units = move |n: i32| (n as i64 * style.size as i64 * 64 + EM as i64 / 2).div_euclid(EM as i64);
        text.char_indices().map(move |(i, c)| {
            let glyph = font::index(c);
            if c == '\t' {
                let from = x;
                (x, last) = ((x / TAB + 1) * TAB, None);
                return (i, c, glyph, from, x);
            }
            if let Some(last) = last.replace(glyph) {
                x += units(style.face.kerning(last, glyph));
            }
            let from = x;
            x += units(style.face.advance(glyph));
            (i, c, glyph, from, x)
        })
    }
    /// How wide a line of text is. The width up to a place in it is where a
    /// cursor belongs.
    pub fn width(&self, text: &str) -> i32 {
        (self.letters(text).last().map_or(0, |l| l.4) + 63 >> 6) as i32
    }
    /// The place in the text that is closest to `x`, in bytes
    pub fn index_at(&self, text: &str, x: i32) -> usize {
        let x = x as i64 * 64;
        self.letters(text).find(|l| x < (l.3 + l.4) / 2).map_or(text.len(), |l| l.0)
    }
    /// How many bytes of the beginning fit into `width`
    pub fn fitting(&self, text: &str, width: i32) -> usize {
        self.letters(text).find(|l| l.4 > width as i64 * 64).map_or(text.len(), |l| l.0)
    }
    /// As much of the beginning as fits into `width`, and whether that is less
    /// than everything. Then there is room left for "…".
    pub fn fit<'a>(&self, text: &'a str, width: i32) -> (&'a str, bool) {
        if self.fitting(text, width) == text.len() {
            return (text, false);
        }
        (text[..self.fitting(text, width - self.width(ELLIPSIS))].trim_end(), true)
    }
    /// From the top of a line to the base line, in pixels, which are `scale` to
    /// a unit: capital letters are in the middle.
    fn base(&self, scale: i32) -> i32 {
        ((self.line * EM + self.face.heights().1 * self.size) * scale + EM) / (2 * EM)
    }
}

impl Canvas<'_> {
    /// Draw a line of text whose line box begins at `x`, `y`. Returns where it
    /// ends.
    pub fn write(&mut self, x: i32, y: i32, text: &str, style: &Style, color: u32) -> i32 {
        let scale = self.scale;
        let clip = self.physical(self.clip);
        let base = y * scale + style.base(scale);
        let size = style.size * scale;
        // Nothing of a letter is further away from its place than its size.
        let seen = clip.y < base + size && clip.y + clip.h > base - 2 * size;
        let mut end = 0;
        for (_, c, glyph, from, to) in style.letters(text) {
            end = to;
            // In quarters of a pixel
            let at = x as i64 * scale as i64 * 4 + (from * scale as i64 + 8 >> 4);
            let (left, quarter) = (at >> 2, (at & 3) as u8);
            if !seen || left + 2 * (size as i64) < clip.x as i64 || c == ' ' {
                continue;
            }
            if left > (clip.x + clip.w + size) as i64 {
                break;
            }
            with_glyph(Key { face: style.face, glyph, size, quarter }, |area, pixels| {
                let at = rect(left as i32 + area.x, base + area.y, area.w, area.h);
                let r = at.intersect(clip);
                for y in r.y..r.y + r.h {
                    let covers = &pixels[((y - at.y) * at.w + r.x - at.x) as usize..];
                    for (p, &cover) in self.row(y, r.x, r.w).iter_mut().zip(covers) {
                        if cover > 0 {
                            *p = blend(*p, color, cover as u32 + (cover as u32 >> 7));
                        }
                    }
                }
            });
        }
        x + (end + 63 >> 6) as i32
    }
    /// A line of text at the left of `r` and in the middle of its height. If it
    /// is too long, it ends with "…".
    pub fn label(&mut self, r: Rect, text: &str, style: &Style, color: u32) {
        let (part, cut) = style.fit(text, r.w);
        let c = &mut self.clipped(r);
        let y = r.y + (r.h - style.line) / 2;
        let end = c.write(r.x, y, part, style, color);
        if cut {
            c.write(end, y, ELLIPSIS, style, color);
        }
    }
    /// The same in the middle of the width
    pub fn centered(&mut self, r: Rect, text: &str, style: &Style, color: u32) {
        let w = style.width(text).min(r.w);
        self.label(rect(r.x + (r.w - w) / 2, r.y, w, r.h), text, style, color);
    }
}

// --- Glyphs. Drawing one from its outline takes a while, so they are kept.

#[derive(Clone, Copy)]
struct Key {
    face: Face,
    glyph: u8,
    /// In pixels
    size: i32,
    /// How far right of a whole pixel it begins
    quarter: u8,
}
impl Key {
    /// Different for every key, and never 0
    fn number(&self) -> u64 {
        (self.size as u64) << 32 | (self.face as u64) << 16 | (self.glyph as u64) << 8 | self.quarter as u64
    }
}

/// Enough for a page of text in several styles, with letters up to size 22
const SLOTS: usize = 512;
const SLOT_PIXELS: usize = 480;

struct Slot {
    /// `Key::number`, or 0 if it is empty
    key: u64,
    area: Rect,
    pixels: [u8; SLOT_PIXELS],
}
struct Cache {
    busy: AtomicBool,
    slots: UnsafeCell<[Slot; SLOTS]>,
}
// `busy` allows one user at a time.
unsafe impl Sync for Cache {}
/// All zero, so that it takes no room in the program's file, and memory only
/// for what is used
static CACHE: Cache = Cache {
    busy: AtomicBool::new(false),
    slots: UnsafeCell::new([const { Slot { key: 0, area: rect(0, 0, 0, 0), pixels: [0; SLOT_PIXELS] } }; SLOTS]),
};

/// Call `f` with the glyph's pixels, 0 to 255 each, and the place of their
/// rectangle relative to the glyph's origin on the base line.
fn with_glyph(key: Key, mut f: impl FnMut(Rect, &[u8])) {
    // Threads only exist on a PC. One that finds the cache in use does without.
    let mine = !CACHE.busy.swap(true, Ordering::Acquire);
    if mine {
        let hash = (key.glyph as usize * 4 + key.quarter as usize) * 7 + key.size as usize * 131 + key.face as usize * 59;
        let slot = unsafe { &mut (*CACHE.slots.get())[hash % SLOTS] };
        if slot.key != key.number() {
            let area = glyph_area(key);
            slot.key = 0;
            if (area.w * area.h) as usize <= SLOT_PIXELS {
                slot.pixels.fill(0);
                draw_glyph(key, area, |x, y, cover| slot.pixels[(y * area.w + x) as usize] = cover);
                (slot.key, slot.area) = (key.number(), area);
            }
        }
        let kept = slot.key != 0;
        if kept {
            f(slot.area, &slot.pixels);
        }
        CACHE.busy.store(false, Ordering::Release);
        if kept {
            return;
        }
    }
    // In rows, which need little room
    let (area, mut row) = (glyph_area(key), [0; 512]);
    for y in area.y..area.y + area.h {
        let line = rect(area.x, y, area.w.min(row.len() as i32), 1);
        row.fill(0);
        draw_glyph(key, line, |x, _, cover| row[x as usize] = cover);
        f(line, &row);
    }
}

fn draw_glyph(key: Key, area: Rect, mut set: impl FnMut(i32, i32, u8)) {
    let steps = |f: &mut dyn FnMut(Step)| outline(key).for_each(f);
    raster::fill(area, steps, |x, y, cover| {
        // Thin lines look too faint when they only touch a pixel. This makes
        // them up to a tenth darker, and leaves full and empty pixels alone.
        let more = cover * (256 - cover) / 640;
        set(x - area.x, y - area.y, (cover + more).min(255) as u8)
    });
}
/// The pixels that the glyph may touch
fn glyph_area(key: Key) -> Rect {
    let (mut low, mut high) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
    let mut add = |p: (i32, i32)| {
        low = (low.0.min(p.0), low.1.min(p.1));
        high = (high.0.max(p.0), high.1.max(p.1));
    };
    for step in outline(key) {
        match step {
            Step::Move(p) | Step::Line(p) => add(p),
            Step::Curve(a, b, p) => [a, b, p].into_iter().for_each(&mut add),
        }
    }
    if low.0 > high.0 {
        return Rect::default();
    }
    let (x, y) = (low.0.div_euclid(ONE), low.1.div_euclid(ONE));
    rect(x, y, (high.0 - 1).div_euclid(ONE) + 1 - x, (high.1 - 1).div_euclid(ONE) + 1 - y)
}
/// The outline in parts of a pixel, with y downwards
fn outline(key: Key) -> impl Iterator<Item = Step> {
    let (x_height, capitals) = key.face.heights();
    let plain = move |v: i32| v * key.size * (ONE / 4) / (EM / 4);
    // Small letters look sharper if they end where a pixel does: those with and
    // without ascenders, and round ones, which reach a little further.
    let whole = move |v: i32| (plain(v) + ONE / 2) / ONE * ONE;
    const ROUND: i32 = EM / 64;
    let known = [(-ROUND, 0), (0, 0), (x_height, whole(x_height)), (x_height + ROUND, whole(x_height)),
        (capitals, whole(capitals)), (capitals + ROUND, whole(capitals))];
    let height = move |v: i32| {
        if key.size >= 30 {
            return plain(v);
        }
        let next = known.iter().position(|k| v < k.0);
        match next {
            Some(0) => plain(v + ROUND),
            None => known[5].1 + plain(v - known[5].0),
            Some(i) => {
                let ((a, from), (b, to)) = (known[i - 1], known[i]);
                from + (to - from) * (v - a) / (b - a)
            }
        }
    };
    let point = move |p: (i32, i32)| (plain(p.0) + key.quarter as i32 * (ONE / 4), -height(p.1));
    key.face.outline(key.glyph).map(move |step| match step {
        Step::Move(p) => Step::Move(point(p)),
        Step::Line(p) => Step::Line(point(p)),
        Step::Curve(a, b, p) => Step::Curve(point(a), point(b), point(p)),
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{vec, vec::Vec};

    const ALL: [Style; 6] = [BODY, STRONG, CAPTION, HEADING, TITLE, MONO];
    const TEXT: &str = "Avião, Tábua: “quê?” 1234 – WAVE\tfjord";

    #[test]
    fn a_place_in_the_text_has_a_position_and_back() {
        for style in ALL {
            let places: Vec<usize> = TEXT.char_indices().map(|c| c.0).chain([TEXT.len()]).collect();
            let mut last = -1;
            for &i in &places {
                let x = style.width(&TEXT[..i]);
                assert!(x > last, "{style:?} {i}");
                last = x;
                assert_eq!(style.index_at(TEXT, x), i, "{style:?} {i}");
            }
            // The nearer side of a letter
            let (left, right) = (style.width("Avi"), style.width("Aviã"));
            assert_eq!([style.index_at("Avião", left + 1), style.index_at("Avião", right - 1)], [3, 5], "{style:?}");
            assert_eq!([style.index_at(TEXT, -5), style.index_at(TEXT, 9999)], [0, TEXT.len()]);
        }
        assert_eq!(MONO.width("çã…x"), 4 * 8);
        assert!(BODY.width("illi") < BODY.width("WMWM") / 2);
        assert!(STRONG.width("texto") > BODY.width("texto"));
        // Kerned, and a tab goes to the next stop
        assert!(TITLE.width("To") < TITLE.width("T") + TITLE.width("o"));
        assert_eq!([BODY.width("\t"), BODY.width("i\t"), MONO.width("12345\t")], [32, 32, 64]);
    }

    #[test]
    fn what_is_too_long_is_cut() {
        for style in ALL {
            assert_eq!(style.fit(TEXT, style.width(TEXT)), (TEXT, false));
            assert_eq!(style.fit("", 0), ("", false));
            for width in 0..style.width(TEXT) {
                let (part, cut) = style.fit(TEXT, width);
                assert!(cut && TEXT.starts_with(part));
                assert!(part.is_empty() || style.width(part) + style.width("…") <= width + 1, "{style:?} {width}");
            }
        }
        assert_eq!(MONO.fit("ab cdef", 4 * 8), ("ab", true));
    }

    fn drawn(w: i32, h: i32, scale: i32, draw: impl FnOnce(&mut Canvas)) -> Vec<u32> {
        let mut pixels = vec![0xFFFFFF; (w * h * scale * scale) as usize];
        draw(&mut Canvas::scaled(&mut pixels, w, h, scale));
        pixels
    }

    #[test]
    fn ink_stays_in_its_line() {
        for (style, scale) in ALL.into_iter().flat_map(|s| [(s, 1), (s, 2), (s, 3)]) {
            let (w, h) = (style.width(TEXT) + 8, style.line + 20);
            let pixels = drawn(w, h, scale, |c| assert_eq!(c.write(4, 10, TEXT, &style, 0), w - 4));
            let row = (w * scale) as usize;
            let used: Vec<usize> = pixels.chunks(row).enumerate().filter(|r| r.1.iter().any(|&p| p < 0x808080)).map(|r| r.0).collect();
            let (top, bottom) = (used[0] as i32, *used.last().unwrap() as i32);
            assert!(top >= 9 * scale && bottom <= (11 + style.line) * scale, "{style:?} {scale}: {top} to {bottom}");
            // The same letters in parts, as when only a strip is drawn again
            let parts = drawn(w, h, scale, |c| {
                for x in (0..w).step_by(7) {
                    c.clipped(rect(x, 0, 7, h)).write(4, 10, TEXT, &style, 0);
                }
            });
            assert!(pixels == parts, "{style:?} {scale}");
        }
    }

    #[test]
    fn large_letters_do_not_need_the_cache() {
        let style = Style { size: 90, line: 100, ..STRONG };
        let pixels = drawn(200, 120, 1, |c| _ = c.write(0, 0, "HÃ", &style, 0));
        let black = pixels.iter().filter(|&&p| p == 0).count();
        assert!((3000..9000).contains(&black), "{black}");
        // Left out where nothing can be seen, and not too far to compute
        drawn(50, 20, 1, |c| _ = c.write(-100_000, 0, &TEXT.repeat(1000), &BODY, 0));
    }
}
