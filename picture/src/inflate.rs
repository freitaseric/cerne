//! Decompression: zlib (RFC 1950) around DEFLATE (RFC 1951)
use crate::{adler, Error, DISTANCES, LENGTHS};
use alloc::vec::Vec;

/// Codes up to this length are found with one look into a table.
const QUICK: u32 = 10;
const LONGEST: usize = 15;

struct Code {
    /// Symbol and length for each start of a code; length 0 if it is longer
    quick: [(u16, u8); 1 << QUICK],
    /// How many codes there are of each length
    counts: [u16; LONGEST + 1],
    /// Ordered by their codes
    symbols: [u16; 288],
}

impl Code {
    /// From the length of each symbol's code. Codes of one length follow each
    /// other, and come before the longer ones.
    fn new(lengths: &[u8]) -> Result<Self, Error> {
        let mut code = Self { quick: [(0, 0); 1 << QUICK], counts: [0; LONGEST + 1], symbols: [0; 288] };
        lengths.iter().for_each(|&l| code.counts[l as usize] += 1);
        code.counts[0] = 0;
        let (mut left, mut firsts, mut places, mut place) = (1i32, [0u32; LONGEST + 1], [0; LONGEST + 1], 0);
        for l in 1..=LONGEST {
            left = left * 2 - code.counts[l] as i32;
            if left < 0 {
                return Err(Error::Damaged); // more codes than there can be
            }
            firsts[l] = (firsts[l - 1] + code.counts[l - 1] as u32) << 1;
            places[l] = place;
            place += code.counts[l] as usize;
        }
        // Unused codes are only allowed if there are none, or just one.
        if left > 0 && (place > 1 || place == 1 && code.counts[1] != 1) {
            return Err(Error::Damaged);
        }
        for (symbol, &l) in lengths.iter().enumerate().filter(|s| *s.1 > 0) {
            let bits = l as u32;
            code.symbols[places[l as usize]] = symbol as u16;
            places[l as usize] += 1;
            if bits <= QUICK {
                // They are stored with their first bit lowest.
                let start = firsts[l as usize].reverse_bits() >> (32 - bits);
                for i in (start as usize..1 << QUICK).step_by(1 << bits) {
                    code.quick[i] = (symbol as u16, l);
                }
            }
            firsts[l as usize] += 1;
        }
        Ok(code)
    }
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}
impl Bits<'_> {
    /// The next 32 bits or more, without taking them. After the end come zeros.
    fn look(&mut self) -> u64 {
        while self.count <= 32 {
            self.held |= (self.data.get(self.at).copied().unwrap_or(0) as u64) << self.count;
            self.at += 1;
            self.count += 8;
        }
        self.held
    }
    fn skip(&mut self, n: u32) -> Result<(), Error> {
        self.held >>= n;
        self.count -= n;
        // What is held but not used yet must not hide that the data has ended.
        if self.at - (self.count / 8) as usize > self.data.len() { Err(Error::Damaged) } else { Ok(()) }
    }
    /// At most 16
    fn take(&mut self, n: u32) -> Result<usize, Error> {
        let value = self.look() & ((1 << n) - 1);
        self.skip(n)?;
        Ok(value as usize)
    }
    fn symbol(&mut self, code: &Code) -> Result<usize, Error> {
        let bits = self.look();
        let (symbol, length) = code.quick[bits as usize & ((1 << QUICK) - 1)];
        if length > 0 {
            self.skip(length as u32)?;
            return Ok(symbol as usize);
        }
        let (mut value, mut first, mut place) = (0, 0, 0);
        for l in 1..=LONGEST {
            value = value << 1 | (bits >> (l - 1) & 1) as usize;
            let count = code.counts[l] as usize;
            if value < first + count {
                self.skip(l as u32)?;
                return Ok(code.symbols[place + value - first] as usize);
            }
            place += count;
            first = (first + count) << 1;
        }
        Err(Error::Damaged)
    }
}

/// Decompress to exactly `size` bytes.
pub fn inflate(data: &[u8], size: usize) -> Result<Vec<u8>, Error> {
    let [method, flags, ..] = *data else { return Err(Error::Damaged) };
    if method & 15 != 8 || method >> 4 > 7 || (method as u32 * 256 + flags as u32) % 31 != 0 || flags & 32 != 0 {
        return Err(Error::Damaged);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(size).map_err(|_| Error::NoMemory)?;
    let mut bits = Bits { data, at: 2, held: 0, count: 0 };
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                bits.take(bits.count % 8)?;
                let (length, check) = (bits.take(16)?, bits.take(16)?);
                let from = bits.at - (bits.count / 8) as usize;
                let part = data.get(from..from + length).ok_or(Error::Damaged)?;
                if length != !check & 0xFFFF || out.len() + length > size {
                    return Err(Error::Damaged);
                }
                out.extend_from_slice(part);
                bits = Bits { data, at: from + length, held: 0, count: 0 };
            }
            1 => {
                let lengths: [u8; 288] = core::array::from_fn(|i| [8, 9, 7, 8][(i >= 144) as usize + (i >= 256) as usize + (i >= 280) as usize]);
                block(&mut bits, &Code::new(&lengths)?, &Code::new(&[5; 32])?, &mut out, size)?;
            }
            2 => {
                let (literals, distances) = read_codes(&mut bits)?;
                block(&mut bits, &literals, &distances, &mut out, size)?;
            }
            _ => return Err(Error::Damaged),
        }
        if last {
            break;
        }
    }
    bits.take(bits.count % 8)?;
    let sum = (0..4).try_fold(0, |sum, _| Ok(sum << 8 | bits.take(8)? as u32))?;
    if out.len() != size || sum != adler(&out) { Err(Error::Damaged) } else { Ok(out) }
}

/// The codes of a block that brings its own
fn read_codes(bits: &mut Bits) -> Result<(Code, Code), Error> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let (literals, distances, n) = (bits.take(5)? + 257, bits.take(5)? + 1, bits.take(4)? + 4);
    if literals > 286 || distances > 30 {
        return Err(Error::Damaged);
    }
    let mut lengths = [0; 19];
    for &i in &ORDER[..n] {
        lengths[i] = bits.take(3)? as u8;
    }
    let code = Code::new(&lengths)?;
    let (mut lengths, mut done) = ([0u8; 286 + 30], 0);
    while done < literals + distances {
        let (value, times) = match bits.symbol(&code)? {
            16 if done > 0 => (lengths[done - 1], 3 + bits.take(2)?),
            16 => return Err(Error::Damaged),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length as u8, 1),
        };
        lengths[..literals + distances].get_mut(done..done + times).ok_or(Error::Damaged)?.fill(value);
        done += times;
    }
    if lengths[256] == 0 {
        return Err(Error::Damaged); // it would never end
    }
    Ok((Code::new(&lengths[..literals])?, Code::new(&lengths[literals..literals + distances])?))
}

fn block(bits: &mut Bits, literals: &Code, distances: &Code, out: &mut Vec<u8>, size: usize) -> Result<(), Error> {
    loop {
        let symbol = bits.symbol(literals)?;
        if symbol == 256 {
            return Ok(());
        }
        if symbol < 256 {
            if out.len() == size {
                return Err(Error::Damaged);
            }
            out.push(symbol as u8);
            continue;
        }
        let &(length, more) = LENGTHS.get(symbol - 257).ok_or(Error::Damaged)?;
        let length = length as usize + bits.take(more as u32)?;
        let &(distance, more) = DISTANCES.get(bits.symbol(distances)?).ok_or(Error::Damaged)?;
        let distance = distance as usize + bits.take(more as u32)?;
        if distance > out.len() || out.len() + length > size {
            return Err(Error::Damaged);
        }
        // Both parts may overlap: what is written is read again.
        let from = out.len() - distance;
        for i in from..from + length {
            out.push(out[i]);
        }
    }
}
