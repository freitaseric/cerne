//! Fonts: a small bitmap one for the kernel, and outlines for everything else.
#![no_std]

// --- Spleen 8x16 by Frederic Cambus, Latin-1 part. See LICENSE-spleen.

pub const WIDTH: usize = 8;
pub const HEIGHT: usize = 16;

static GLYPHS: &[u8; 256 * HEIGHT] = include_bytes!("spleen-8x16.bin");

/// 16 rows, leftmost pixel in the highest bit. Unknown characters show as `?`.
pub fn glyph(c: char) -> &'static [u8] {
    let c = if (c as u32) < 256 { c as usize } else { '?' as usize };
    &GLYPHS[c * HEIGHT..][..HEIGHT]
}

// --- Outlines, in files that tools/font.py makes and describes

/// Lengths are in this fraction of the font's size.
pub const EM: i32 = 1024;
/// Characters besides ASCII and Latin-1; the same as in tools/font.py
const EXTRA: &str = "ŒœŠšŽžŸ–—‘’‚“”„•…€™←↑→↓−";
const GLYPH_COUNT: usize = 95 + 96 + 24;
const HEAD: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    /// Inter, for interfaces. See LICENSE-inter.
    Regular,
    Semibold,
    /// JetBrains Mono, for code, a little larger than it was designed: at size
    /// 13, characters are 8 wide. See LICENSE-jetbrains-mono.
    Mono,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Move((i32, i32)),
    Line((i32, i32)),
    /// Two control points, and where it ends
    Curve((i32, i32), (i32, i32), (i32, i32)),
}

/// The number of a character's glyph, in all faces; that of `?` if there is none
pub fn index(c: char) -> u8 {
    let n = match c as u32 {
        n @ 32..127 => n - 32,
        n @ 160..256 => n - 160 + 95,
        0..32 | 127 => 0, // control characters look like a space
        _ => EXTRA.chars().position(|e| e == c).map_or('?' as u32 - 32, |i| i as u32 + 95 + 96),
    };
    n as u8
}

impl Face {
    fn data(self) -> &'static [u8] {
        match self {
            Face::Regular => include_bytes!("regular.bin"),
            Face::Semibold => include_bytes!("semibold.bin"),
            Face::Mono => include_bytes!("mono.bin"),
        }
    }
    fn number(self, at: usize) -> i32 {
        u16::from_le_bytes([self.data()[at], self.data()[at + 1]]) as i32
    }
    /// Height of an "x" and of capital letters
    pub fn heights(self) -> (i32, i32) {
        (self.number(0), self.number(2))
    }
    pub fn advance(self, glyph: u8) -> i32 {
        self.number(HEAD + 2 * glyph as usize)
    }
    /// What to add between two glyphs
    pub fn kerning(self, left: u8, right: u8) -> i32 {
        let (rows, columns) = (self.number(4) as usize, self.number(6) as usize);
        let classes = HEAD + 4 * GLYPH_COUNT + 2;
        let data = self.data();
        let (row, column) = (data[classes + left as usize], data[classes + GLYPH_COUNT + right as usize]);
        debug_assert!((row as usize) < rows && (column as usize) < columns);
        data[classes + 2 * GLYPH_COUNT + row as usize * columns + column as usize] as i8 as i32
    }
    /// Closed shapes with y upwards from the base line; those that run the
    /// other way are holes.
    pub fn outline(self, glyph: u8) -> impl Iterator<Item = Step> {
        let (classes, places) = (HEAD + 4 * GLYPH_COUNT + 2, HEAD + 2 * GLYPH_COUNT + 2 * glyph as usize);
        let first = classes + 2 * GLYPH_COUNT + (self.number(4) * self.number(6)) as usize;
        let mut data = self.data()[first + self.number(places) as usize..first + self.number(places + 2) as usize].iter();
        let (mut pos, mut run) = ((0, 0), 0);
        core::iter::from_fn(move || {
            if run & 63 == 0 {
                run = *data.next()?;
            }
            run -= 1;
            let mut number = || {
                let (mut n, mut shift) = (0, 0);
                for b in data.by_ref() {
                    n |= (*b as i32 & 127) << shift;
                    shift += 7;
                    if *b < 128 {
                        break;
                    }
                }
                if n & 1 == 0 { n >> 1 } else { -(n >> 1) }
            };
            let mut point = || {
                pos = (pos.0 + number(), pos.1 + number());
                pos
            };
            Some(match run >> 6 {
                0 => Step::Move(point()),
                1 => Step::Line(point()),
                _ => Step::Curve(point(), point(), point()),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_has_an_outline() {
        let all = (' '..='~').chain('\u{A0}'..='ÿ').chain(EXTRA.chars());
        assert_eq!(all.clone().count(), GLYPH_COUNT);
        for face in [Face::Regular, Face::Semibold, Face::Mono] {
            for (i, c) in all.clone().enumerate() {
                assert_eq!(index(c) as usize, i);
                let (mut steps, mut inside) = (0, true);
                for step in face.outline(i as u8) {
                    let (Step::Move(p) | Step::Line(p) | Step::Curve(.., p)) = step;
                    inside &= (-200..1400).contains(&p.0) && (-400..1200).contains(&p.1);
                    steps += 1;
                }
                let blank = matches!(c, ' ' | '\u{A0}');
                assert!(inside && (steps == 0) == blank && face.advance(i as u8) > 0, "{face:?} {c:?}: {steps}");
                assert!(face != Face::Mono || (face.advance(i as u8) * 13 + 512) / EM == 8, "{c:?}");
            }
        }
        assert_eq!([index('字'), index('\n')], [index('?'), index(' ')]);
        let [t, o] = ['T', 'o'].map(index);
        assert!(Face::Regular.kerning(t, o) < -50 && Face::Mono.kerning(t, o) == 0);
    }
}
