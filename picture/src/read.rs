//! Reading PNG files
use crate::{crc, expected, inflate::inflate, Error, Limits, Picture, SIGNATURE};
use alloc::vec::Vec;

const GRAY: u8 = 0;
const RGB: u8 = 2;
const PALETTE: u8 = 3;
const GRAY_ALPHA: u8 = 4;
const RGB_ALPHA: u8 = 6;

/// For each pass of an interlaced picture: its first column and row, and the
/// steps to the next ones
const PASSES: [[usize; 4]; 7] = [[0, 0, 8, 8], [4, 0, 8, 8], [0, 4, 4, 8], [2, 0, 4, 4], [0, 2, 2, 4], [1, 0, 2, 2], [0, 1, 1, 2]];

struct Head {
    w: usize,
    h: usize,
    /// Bits of a sample
    depth: usize,
    kind: u8,
    interlaced: bool,
}
impl Head {
    fn parse(data: &[u8], limits: &Limits) -> Result<Self, Error> {
        let &[w0, w1, w2, w3, h0, h1, h2, h3, depth, kind, method, filter, interlace] = data else {
            return Err(Error::Damaged);
        };
        let (w, h) = (u32::from_be_bytes([w0, w1, w2, w3]), u32::from_be_bytes([h0, h1, h2, h3]));
        let depths: &[u8] = match kind {
            GRAY => &[1, 2, 4, 8, 16],
            PALETTE => &[1, 2, 4, 8],
            RGB | GRAY_ALPHA | RGB_ALPHA => &[8, 16],
            _ => return Err(Error::Damaged),
        };
        if w == 0 || h == 0 || !depths.contains(&depth) {
            return Err(Error::Damaged);
        }
        if method > 0 || filter > 0 || interlace > 1 {
            return Err(Error::Unsupported);
        }
        if w > limits.side.min(i32::MAX as u32) || h > limits.side.min(i32::MAX as u32) {
            return Err(Error::TooLarge);
        }
        Ok(Self { w: w as usize, h: h as usize, depth: depth as usize, kind, interlaced: interlace == 1 })
    }
    fn samples(&self) -> usize {
        match self.kind {
            RGB => 3,
            GRAY_ALPHA => 2,
            RGB_ALPHA => 4,
            _ => 1,
        }
    }
    fn row_bytes(&self, w: usize) -> usize {
        (w * self.samples() * self.depth).div_ceil(8)
    }
    /// First column and row, their steps, and the size of each part
    fn passes(&self) -> impl Iterator<Item = ([usize; 4], usize, usize)> + use<> {
        let (w, h) = (self.w, self.h);
        let all: &[[usize; 4]] = if self.interlaced { &PASSES } else { &[[0, 0, 1, 1]] };
        let sized = all.iter().map(move |&[x, y, dx, dy]| {
            ([x, y, dx, dy], w.saturating_sub(x).div_ceil(dx), h.saturating_sub(y).div_ceil(dy))
        });
        sized.filter(|p| p.1 > 0 && p.2 > 0)
    }
}

/// Read a PNG file. `limits` are checked before memory is used.
pub fn decode(data: &[u8], limits: &Limits) -> Result<Picture, Error> {
    let mut rest = data.strip_prefix(SIGNATURE).ok_or(Error::NotPng)?;
    let (mut head, mut palette, mut clear): (Option<Head>, &[u8], Option<&[u8]>) = (None, &[], None);
    // The compressed pixels, and whether something else has followed them
    let (mut packed, mut over) = (Vec::new(), false);
    loop {
        let (length, name) = match rest {
            [a, b, c, d, name @ ..] if name.len() >= 4 => (u32::from_be_bytes([*a, *b, *c, *d]) as usize, &name[..4]),
            _ => return Err(Error::Damaged),
        };
        let (chunk, after) = rest[8..].split_at_checked(length).ok_or(Error::Damaged)?;
        let (sum, after) = after.split_at_checked(4).ok_or(Error::Damaged)?;
        if sum != crc(name, chunk).to_be_bytes() {
            return Err(Error::Damaged);
        }
        rest = after;
        over |= name != b"IDAT" && !packed.is_empty();
        match (name, &head) {
            (b"IHDR", None) => head = Some(Head::parse(chunk, limits)?),
            (b"IHDR", _) | (_, None) => return Err(Error::Damaged),
            (b"PLTE", Some(h)) => {
                let gray = matches!(h.kind, GRAY | GRAY_ALPHA);
                let most = if h.kind == PALETTE { 1 << h.depth } else { 256 };
                if over || gray || !palette.is_empty() || chunk.is_empty() || chunk.len() % 3 != 0 || chunk.len() / 3 > most {
                    return Err(Error::Damaged);
                }
                palette = chunk;
            }
            (b"tRNS", Some(h)) => {
                let fits = match h.kind {
                    GRAY => chunk.len() == 2,
                    RGB => chunk.len() == 6,
                    PALETTE => chunk.len() <= palette.len() / 3,
                    _ => false,
                };
                if over || !fits || clear.is_some() {
                    return Err(Error::Damaged);
                }
                clear = Some(chunk);
            }
            (b"IDAT", _) if over => return Err(Error::Damaged),
            (b"IDAT", _) => {
                packed.try_reserve(chunk.len()).map_err(|_| Error::NoMemory)?;
                packed.extend_from_slice(chunk);
            }
            (b"IEND", _) => break,
            // A small first letter means that it can be left out.
            _ if name[0] & 32 != 0 => {}
            _ => return Err(Error::Unsupported),
        }
    }
    let head = head.ok_or(Error::Damaged)?;
    if packed.is_empty() || head.kind == PALETTE && palette.is_empty() {
        return Err(Error::Damaged);
    }

    let pixels = head.w.checked_mul(head.h).ok_or(Error::TooLarge)?;
    // At most 8 bytes for a pixel, 4 in the result, and a filter for each row
    let most = pixels.checked_mul(12).and_then(|n| n.checked_add(2 * head.h + packed.len())).ok_or(Error::TooLarge)?;
    let size = head.passes().map(|(_, w, h)| (head.row_bytes(w) + 1) * h).sum::<usize>();
    if most > limits.memory && size + 4 * pixels + packed.len() > limits.memory {
        return Err(Error::TooLarge);
    }
    let mut raw = inflate(&packed, size)?;
    drop(packed);
    let mut out = Vec::new();
    out.try_reserve_exact(pixels).map_err(|_| Error::NoMemory)?;
    out.resize(pixels, 0);

    let colors = Colors { head: &head, palette, clear };
    let mut raw = &mut raw[..];
    for ([x, y, dx, dy], w, h) in head.passes() {
        let (part, others) = raw.split_at_mut((head.row_bytes(w) + 1) * h);
        raw = others;
        let mut above: &[u8] = &[];
        for (row, line) in part.chunks_mut(head.row_bytes(w) + 1).enumerate() {
            let (filter, line) = line.split_at_mut(1);
            unfilter(filter[0], line, above, (head.samples() * head.depth).div_ceil(8))?;
            let to = out[(y + row * dy) * head.w + x..].iter_mut().step_by(dx).take(w);
            for (i, p) in to.enumerate() {
                *p = colors.pixel(line, i)?;
            }
            above = line;
        }
    }
    Ok(Picture { w: head.w as i32, h: head.h as i32, pixels: out })
}

/// `above` is empty for the first row. `back` is the distance to the byte that
/// means the same in the pixel to the left.
fn unfilter(filter: u8, line: &mut [u8], above: &[u8], back: usize) -> Result<(), Error> {
    if filter > 4 {
        return Err(Error::Damaged);
    }
    for i in 0..if filter > 0 { line.len() } else { 0 } {
        let left = if i >= back { line[i - back] } else { 0 };
        let up = above.get(i).copied().unwrap_or(0);
        let corner = if i >= back { above.get(i - back).copied().unwrap_or(0) } else { 0 };
        line[i] = line[i].wrapping_add(expected(filter, left, up, corner));
    }
    Ok(())
}

struct Colors<'a> {
    head: &'a Head,
    palette: &'a [u8],
    /// The color that is transparent, or the alpha values of the palette
    clear: Option<&'a [u8]>,
}
impl Colors<'_> {
    /// The pixel at a place in a row
    fn pixel(&self, line: &[u8], at: usize) -> Result<u32, Error> {
        let (kind, depth, samples) = (self.head.kind, self.head.depth, self.head.samples());
        let whole = |data: &[u8], i: usize| (data[2 * i] as u32) << 8 | data[2 * i + 1] as u32;
        let sample = |i: usize| match depth {
            8 => line[at * samples + i] as u32,
            16 => whole(line, at * samples + i),
            _ => (line[at * depth / 8] >> (8 - depth - at * depth % 8)) as u32 & ((1 << depth) - 1),
        };
        if kind == PALETTE {
            let i = sample(0) as usize;
            let &[r, g, b] = self.palette.get(3 * i..3 * i + 3).ok_or(Error::Damaged)? else { unreachable!() };
            let alpha = self.clear.and_then(|c| c.get(i)).copied().unwrap_or(255);
            return Ok(u32::from_be_bytes([alpha, r, g, b]));
        }
        let most = (1 << depth) - 1;
        // To 8 bits, rounded
        let byte = |i: usize| (sample(i) * 255 + most / 2) / most;
        let colors = if kind == RGB || kind == RGB_ALPHA { 3 } else { 1 };
        let alpha = match self.clear {
            _ if samples > colors => byte(colors),
            Some(c) if (0..colors).all(|i| whole(c, i) & most == sample(i)) => 0,
            _ => 255,
        };
        let [r, g, b] = if colors == 3 { [byte(0), byte(1), byte(2)] } else { [byte(0); 3] };
        Ok(alpha << 24 | r << 16 | g << 8 | b)
    }
}
