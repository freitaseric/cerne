//! Memory that several processes can map. Also how a program gets at the
//! screen, and a driver at its device. Lives as long as a descriptor or a mapping refers to it.
use super::{frame, page_down, page_up, paging, PAGE};
use crate::display::{self, Framebuffer};
use abi::{Errno, MAX_SHARED};
use alloc::{sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Frames in use by all shared memory. At most half of the RAM.
static USED: AtomicUsize = AtomicUsize::new(0);

pub enum SharedMemory {
    Ram(Vec<u64>),
    Display(Framebuffer),
    /// Registers of a device
    Device { phys: u64, pages: usize },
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
    /// The pages that contain `size` bytes at `phys`. The caller has made sure
    /// that they belong to a device.
    pub fn device(phys: u64, size: u64) -> Arc<Self> {
        let start = page_down(phys);
        Arc::new(Self::Device { phys: start, pages: ((page_up(phys + size) - start) / PAGE) as usize })
    }
    pub fn pages(&self) -> usize {
        match self {
            Self::Ram(f) => f.len(),
            Self::Display(fb) => fb.pages(),
            Self::Device { pages, .. } => *pages,
        }
    }
    pub fn page(&self, i: usize) -> u64 {
        match self {
            Self::Ram(f) => f[i],
            Self::Display(fb) => fb.phys + i as u64 * PAGE,
            Self::Device { phys, .. } => phys + i as u64 * PAGE,
        }
    }
    pub fn is_ram(&self) -> bool {
        matches!(self, Self::Ram(_))
    }
    /// For its page-table entries, besides the usual ones
    pub fn page_flags(&self) -> u64 {
        match self {
            Self::Ram(_) => 0,
            Self::Display(_) => paging::WRITE_COMBINING,
            Self::Device { .. } => paging::UNCACHED,
        }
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
            Self::Device { .. } => {}
        }
    }
}
