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

macro_rules! mono {
    ($file:literal) => {{
        static DATA: &[u8] = include_bytes!($file);
        DATA
    }};
}

/// A glyph of the smooth font (JetBrains Mono, see LICENSE-jetbrains-mono),
/// `width` x `2 * width` pixels with 4 bits of coverage each. `width` is 8, 16
/// or 32. Programs that do not call this do not carry the font.
pub fn smooth(c: char, width: usize) -> &'static [u8] {
    let data = match width {
        8 => mono!("mono-8x16.bin"),
        16 => mono!("mono-16x32.bin"),
        _ => mono!("mono-32x64.bin"),
    };
    let c = if (32..256).contains(&(c as u32)) { c as usize } else { '?' as usize };
    let bytes = width * width;
    &data[(c - 32) * bytes..][..bytes]
}
