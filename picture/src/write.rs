//! Writing PNG files
use crate::{crc, deflate::deflate, expected, SIGNATURE};
use alloc::{vec, vec::Vec};

/// Make a PNG file of `w` x `h` pixels, line by line. Without `alpha`, the
/// highest byte of each means nothing, as in a window's pixels.
pub fn encode(w: i32, h: i32, pixels: &[u32], alpha: bool) -> Vec<u8> {
    assert!(w > 0 && h > 0 && pixels.len() == w as usize * h as usize, "{w}x{h} needs as many pixels");
    let samples = if alpha { 4 } else { 3 };
    let bytes = w as usize * samples;
    let mut raw = Vec::with_capacity((bytes + 1) * h as usize);
    let (mut line, mut above) = (vec![0; bytes], vec![0; bytes]);
    for row in pixels.chunks(w as usize) {
        core::mem::swap(&mut line, &mut above);
        for (to, p) in line.chunks_mut(samples).zip(row) {
            let [a, r, g, b] = p.to_be_bytes();
            to.copy_from_slice(&[r, g, b, a][..samples]);
        }
        // What is left over by a filter
        let rest = |filter: u8, i: usize| {
            let (left, corner) = if i >= samples { (line[i - samples], above[i - samples]) } else { (0, 0) };
            line[i].wrapping_sub(expected(filter, left, above[i], corner))
        };
        // The one with the smallest numbers will probably be compressed best.
        let size = |f: &u8| (0..bytes).map(|i| (rest(*f, i) as i8).unsigned_abs() as u32).sum::<u32>();
        let best = (0..=4).min_by_key(size).unwrap();
        raw.push(best);
        raw.extend((0..bytes).map(|i| rest(best, i)));
    }

    let mut out = SIGNATURE.to_vec();
    let mut chunk = |name: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(name);
        out.extend(data);
        out.extend(crc(name, data).to_be_bytes());
    };
    let mut head = [w.to_be_bytes(), h.to_be_bytes()].concat();
    head.extend([8, if alpha { 6 } else { 2 }, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &deflate(&raw));
    chunk(b"IEND", &[]);
    out
}
