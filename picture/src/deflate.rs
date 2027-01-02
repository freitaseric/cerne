//! Compression: zlib around DEFLATE, with the codes that are always the same.
//! shortcut: codes made for the data would save about a fifth; add them if the
//! size of screen captures matters.
use crate::{adler, DISTANCES, LENGTHS};
use alloc::{vec, vec::Vec};

const WINDOW: usize = 32 << 10;
const HASH_BITS: u32 = 13;
const LONGEST: usize = 258;
/// How many earlier places with the same beginning to compare
const TRIES: usize = 16;

struct Bits {
    out: Vec<u8>,
    held: u64,
    count: u32,
}
impl Bits {
    fn put(&mut self, value: u32, n: u32) {
        self.held |= (value as u64) << self.count;
        self.count += n;
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }
    /// A Huffman code, which goes out from its highest bit
    fn code(&mut self, code: u32, n: u32) {
        self.put(code.reverse_bits() >> (32 - n), n);
    }
    fn symbol(&mut self, s: u32) {
        match s {
            0..144 => self.code(0x30 + s, 8),
            144..256 => self.code(0x190 + s - 144, 9),
            256..280 => self.code(s - 256, 7),
            _ => self.code(0xC0 + s - 280, 8),
        }
    }
    /// The code that `value` belongs to, and the rest of it
    fn number(table: &[(u16, u8)], value: usize) -> (u32, u32, u32) {
        let i = table.partition_point(|t| t.0 as usize <= value) - 1;
        (i as u32, value as u32 - table[i].0 as u32, table[i].1 as u32)
    }
}

pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits { out: vec![0x78, 0x01], held: 0, count: 0 };
    bits.put(0b011, 3); // the last block, with the fixed codes
    // Places + 1 with the same hash: the latest, and the one before each
    let (mut latest, mut before) = (vec![0u32; 1 << HASH_BITS], vec![0u32; WINDOW]);
    let mut at = 0;
    while at < data.len() {
        let (mut best, mut distance) = (0, 0);
        let most = (data.len() - at).min(LONGEST);
        let hash = |at: usize| {
            let n = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], 0]);
            (n.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
        };
        if most >= 3 {
            let mut from = latest[hash(at)] as usize;
            for _ in 0..TRIES {
                if from == 0 || at - (from - 1) > WINDOW {
                    break;
                }
                let same = data[from - 1..].iter().zip(&data[at..at + most]).take_while(|(a, b)| a == b).count();
                if same > best {
                    (best, distance) = (same, at - (from - 1));
                }
                let next = before[(from - 1) % WINDOW] as usize;
                // Older entries have been overwritten by newer ones.
                from = if same == most || next >= from { 0 } else { next };
            }
        }
        let length = if best >= 3 { best } else { 1 };
        if best >= 3 {
            let (code, rest, n) = Bits::number(&LENGTHS, best);
            bits.symbol(257 + code);
            bits.put(rest, n);
            let (code, rest, n) = Bits::number(&DISTANCES, distance);
            bits.code(code, 5);
            bits.put(rest, n);
        } else {
            bits.symbol(data[at] as u32);
        }
        for i in at..(at + length).min(data.len().saturating_sub(2)) {
            let first = &mut latest[hash(i)];
            before[i % WINDOW] = core::mem::replace(first, i as u32 + 1);
        }
        at += length;
    }
    bits.symbol(256);
    bits.put(0, 7); // to a whole byte
    bits.out.extend(adler(data).to_be_bytes());
    bits.out
}
