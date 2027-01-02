//! Pictures in PNG files: reading all kinds of them, and writing one kind.
//! Gamma, color profiles and everything else in extra chunks are ignored, so
//! colors are taken as they are. Damaged files are errors, never panics.
#![no_std]
extern crate alloc;

mod deflate;
mod inflate;
mod read;
mod write;

use alloc::vec::Vec;
pub use read::decode;
pub use write::encode;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Picture {
    pub w: i32,
    pub h: i32,
    /// Line by line, 0xAARRGGBB; AA = 0xFF is opaque
    pub pixels: Vec<u32>,
}

/// What a file may ask for
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The largest width and height
    pub side: u32,
    /// Bytes of memory while decoding, including the result
    pub memory: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    NotPng,
    Damaged,
    /// Correct, as far as one can tell, but with something nobody knows
    Unsupported,
    /// More than the limits allow
    TooLarge,
    NoMemory,
}
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str(match self {
            Error::NotPng => "this is not a PNG file",
            Error::Damaged => "the file is damaged or incomplete",
            Error::Unsupported => "this kind of PNG file is not supported",
            Error::TooLarge => "the picture is too large",
            Error::NoMemory => "there is not enough memory",
        })
    }
}

impl Picture {
    /// The same picture in another size. Every pixel is the average of those
    /// that it stands for.
    pub fn scaled(&self, w: i32, h: i32) -> Picture {
        Picture { w, h, pixels: scale(&self.pixels, (self.w, self.h), (w, h)) }
    }
}

/// `Picture::scaled` for pixels that are somewhere else. All sizes are above 0.
pub fn scale(pixels: &[u32], from: (i32, i32), to: (i32, i32)) -> Vec<u32> {
    let (fw, fh) = (from.0 as usize, from.1 as usize);
    let (w, h) = (to.0 as usize, to.1 as usize);
    let part = |i: usize, n: usize, of: usize| (i * of / n, ((i + 1) * of / n).max(i * of / n + 1));
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (top, bottom) = part(y, h, fh);
        for x in 0..w {
            let (left, right) = part(x, w, fw);
            let (mut sum, mut alpha) = ([0u64; 3], 0);
            for line in top..bottom {
                for p in &pixels[line * fw + left..line * fw + right] {
                    let a = (p >> 24) as u64;
                    alpha += a;
                    for (s, shift) in sum.iter_mut().zip([16, 8, 0]) {
                        *s += (p >> shift & 0xFF) as u64 * a;
                    }
                }
            }
            let n = ((bottom - top) * (right - left)) as u64;
            let [r, g, b] = sum.map(|s| (s / alpha.max(1)) as u32);
            out.push(((alpha / n) as u32) << 24 | r << 16 | g << 8 | b);
        }
    }
    out
}

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// The checksum of a chunk's name and data
fn crc(name: &[u8], data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let (mut table, mut n) = ([0; 256], 0);
        while n < 256 {
            let (mut c, mut bit) = (n as u32, 0);
            while bit < 8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ c >> 1 } else { c >> 1 };
                bit += 1;
            }
            table[n] = c;
            n += 1;
        }
        table
    };
    !name.iter().chain(data).fold(!0, |c, b| TABLE[((c ^ *b as u32) & 0xFF) as usize] ^ c >> 8)
}

/// The checksum of compressed data, before compression
fn adler(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1, 0);
    // As many as fit without an overflow
    for part in data.chunks(5552) {
        for &byte in part {
            a += byte as u32;
            b += a;
        }
        (a, b) = (a % 65521, b % 65521);
    }
    b << 16 | a
}

/// The byte that a filter expects, from those to the left, above, and both
fn expected(filter: u8, left: u8, up: u8, corner: u8) -> u8 {
    match filter {
        0 => 0,
        1 => left,
        2 => up,
        3 => ((left as u16 + up as u16) / 2) as u8,
        _ => {
            // Paeth: the one closest to left + up - corner
            let (a, b, c) = (left as i16, up as i16, corner as i16);
            let (da, db, dc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
            if da <= db && da <= dc { left } else if db <= dc { up } else { corner }
        }
    }
}

// --- Numbers that DEFLATE uses in both directions: for lengths from 3 and
// distances from 1, where each code begins, and how many bits follow

const LENGTHS: [(u16, u8); 29] = [
    (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 1), (13, 1), (15, 1), (17, 1), (19, 2), (23, 2),
    (27, 2), (31, 2), (35, 3), (43, 3), (51, 3), (59, 3), (67, 4), (83, 4), (99, 4), (115, 4), (131, 5), (163, 5), (195, 5),
    (227, 5), (258, 0),
];
const DISTANCES: [(u16, u8); 30] = [
    (1, 0), (2, 0), (3, 0), (4, 0), (5, 1), (7, 1), (9, 2), (13, 2), (17, 3), (25, 3), (33, 4), (49, 4), (65, 5), (97, 5),
    (129, 6), (193, 6), (257, 7), (385, 7), (513, 8), (769, 8), (1025, 9), (1537, 9), (2049, 10), (3073, 10), (4097, 11),
    (6145, 11), (8193, 12), (12289, 12), (16385, 13), (24577, 13),
];
