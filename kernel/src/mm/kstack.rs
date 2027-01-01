//! Kernel stacks, each below an unmapped guard area so that an overflow faults
//! instead of silently corrupting memory.
use super::{frame, paging, PAGE};
use crate::sync::SpinLock;
use abi::Errno;
use alloc::vec::Vec;

pub const BASE: u64 = 0xFFFF_C000_0000_0000;
const SLOT: u64 = 64 << 10;
const PAGES: u64 = 8;

/// (slots ever used, slots free for reuse)
static SLOTS: SpinLock<(u64, Vec<u64>)> = SpinLock::new((0, Vec::new()));

pub struct KernelStack(u64);

impl KernelStack {
    pub fn new() -> Result<Self, Errno> {
        let slot = {
            let mut s = SLOTS.lock();
            s.1.pop().unwrap_or_else(|| {
                s.0 += 1;
                s.0 - 1
            })
        };
        let stack = Self(slot); // from here on, Drop cleans up a partial stack
        for i in 1..=PAGES {
            let f = frame::alloc().ok_or(Errno::NoMemory)?;
            if let Err(e) = paging::map_kernel(stack.top() - i * PAGE, f) {
                frame::free(f, 1);
                return Err(e);
            }
        }
        Ok(stack)
    }
    pub fn top(&self) -> u64 {
        BASE + (self.0 + 1) * SLOT
    }
}

impl Drop for KernelStack {
    fn drop(&mut self) {
        for i in 1..=PAGES {
            if let Some(f) = paging::unmap_kernel(self.top() - i * PAGE) {
                frame::free(f, 1);
            }
        }
        SLOTS.lock().1.push(self.0);
    }
}
