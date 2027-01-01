//! Memory that several processes can map. Also how a program gets at the
//! screen. Lives as long as a descriptor or a mapping refers to it.
use super::{frame, PAGE};
use crate::display::{self, Framebuffer};
use abi::{Errno, MAX_SHARED};
use alloc::{sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Frames in use by all shared memory. At most half of the RAM.
static USED: AtomicUsize = AtomicUsize::new(0);

pub enum SharedMemory {
    Ram(Vec<u64>),
    Display(Framebuffer),
}

impl SharedMemory {
    pub fn new(size: u64) -> Result<Arc<Self>, Errno> {
        if size == 0 {
            return Err(Errno::Invalid);
        }
        if size > MAX_SHARED {
            return Err(Errno::TooBig);
        }
        let n = size.div_ceil(PAGE) as usize;
        let mut frames = Vec::new();
        frames.try_reserve_exact(n).map_err(|_| Errno::NoMemory)?;
        let mut memory = Self::Ram(frames); // Drop cleans up a partial one
        for _ in 0..n {
            let Self::Ram(frames) = &mut memory else { unreachable!() };
            if USED.load(Relaxed) >= frame::stats().1 / 2 {
                return Err(Errno::NoMemory);
            }
            frames.push(frame::alloc().ok_or(Errno::NoMemory)?);
            USED.fetch_add(1, Relaxed);
        }
        Ok(Arc::new(memory))
    }
    pub fn display() -> Result<Arc<Self>, Errno> {
        Ok(Arc::new(Self::Display(display::claim()?)))
    }
    pub fn pages(&self) -> usize {
        match self {
            Self::Ram(f) => f.len(),
            Self::Display(fb) => fb.pages(),
        }
    }
    pub fn page(&self, i: usize) -> u64 {
        match self {
            Self::Ram(f) => f[i],
            Self::Display(fb) => fb.phys + i as u64 * PAGE,
        }
    }
    pub fn is_display(&self) -> bool {
        matches!(self, Self::Display(_))
    }
}

impl Drop for SharedMemory {
    fn drop(&mut self) {
        match self {
            Self::Ram(frames) => {
                frames.iter().for_each(|&f| frame::free(f, 1));
                USED.fetch_sub(frames.len(), Relaxed);
            }
            Self::Display(_) => display::release(),
        }
    }
}
