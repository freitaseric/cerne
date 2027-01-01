//! The Spleen 8x16 bitmap font by Frederic Cambus, Latin-1 part.
//! See LICENSE-spleen.
#![no_std]

pub const WIDTH: usize = 8;
pub const HEIGHT: usize = 16;

static GLYPHS: &[u8; 256 * HEIGHT] = include_bytes!("spleen-8x16.bin");

/// 16 rows, leftmost pixel in the highest bit. Unknown characters show as `?`.
pub fn glyph(c: char) -> &'static [u8] {
    let c = if (c as u32) < 256 { c as usize } else { '?' as usize };
    &GLYPHS[c * HEIGHT..][..HEIGHT]
}
