//! Physical frame allocator: one bit per 4 KiB frame, set when free.
use super::{phys_to_ptr, MAX_PHYS, PAGE};
use crate::sync::SpinLock;

const FRAMES: usize = (MAX_PHYS / PAGE) as usize;

struct Frames {
    free_bits: [u64; FRAMES / 64],
    free: usize,
    total: usize,
    /// No free bit exists in any word before this one.
    first: usize,
}

static POOL: SpinLock<Frames> =
    SpinLock::new(Frames { free_bits: [0; FRAMES / 64], free: 0, total: 0, first: 0 });

impl Frames {
    fn is_free(&self, i: usize) -> bool {
        self.free_bits[i / 64] >> (i % 64) & 1 != 0
    }
    fn mark(&mut self, i: usize, free: bool) {
        assert!(self.is_free(i) != free, "frame {i:#x} freed or allocated twice");
        self.free_bits[i / 64] ^= 1 << (i % 64);
        if free {
            self.free += 1;
            self.first = self.first.min(i / 64);
        } else {
            self.free -= 1;
        }
    }
}

/// Hand a range of usable RAM to the allocator, skipping `reserved` ranges.
pub fn add_region(start: u64, end: u64, reserved: &[(u64, u64)]) {
    let mut pool = POOL.lock();
    let end = end.min(MAX_PHYS) / PAGE;
    for i in start.div_ceil(PAGE)..end {
        let a = i * PAGE;
        let taken = reserved.iter().any(|&(s, e)| a < e && a + PAGE > s);
        if !taken && !pool.is_free(i as usize) {
            pool.mark(i as usize, true);
            pool.total += 1;
        }
    }
}

/// Give back memory that was reserved during boot.
pub fn release_reserved(start: u64, end: u64) {
    add_region(start, end, &[]);
}

/// One zeroed frame, by physical address.
pub fn alloc() -> Option<u64> {
    let i = {
        let mut pool = POOL.lock();
        let first = pool.first;
        let word = first + pool.free_bits[first..].iter().position(|&w| w != 0)?;
        pool.first = word;
        let i = word * 64 + pool.free_bits[word].trailing_zeros() as usize;
        pool.mark(i, false);
        i
    };
    let phys = i as u64 * PAGE;
    unsafe { phys_to_ptr::<u8>(phys).write_bytes(0, PAGE as usize) };
    Some(phys)
}

/// `n` physically consecutive frames, not zeroed.
pub fn alloc_contiguous(n: usize) -> Option<u64> {
    let mut pool = POOL.lock();
    let (mut start, mut i) = (pool.first * 64, pool.first * 64);
    while i < FRAMES {
        if i % 64 == 0 && pool.free_bits[i / 64] == 0 {
            i += 64;
            start = i;
            continue;
        }
        if !pool.is_free(i) {
            start = i + 1;
        } else if i + 1 - start == n {
            (start..=i).for_each(|f| pool.mark(f, false));
            return Some(start as u64 * PAGE);
        }
        i += 1;
    }
    None
}

pub fn free(phys: u64, n: usize) {
    let mut pool = POOL.lock();
    (0..n).for_each(|i| pool.mark((phys / PAGE) as usize + i, true));
}

/// (free, total) frames
pub fn stats() -> (usize, usize) {
    let pool = POOL.lock();
    (pool.free, pool.total)
}
