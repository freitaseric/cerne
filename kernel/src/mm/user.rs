//! The memory of one process: which ranges it may use, under a page quota.
//! Pages are allocated on first touch.
use super::shared::SharedMemory;
use super::{frame, page_down, page_up, paging, phys_to_ptr, PAGE};
use abi::Errno;
use alloc::{sync::Arc, vec::Vec};

pub const USER_MIN: u64 = 0x1_0000;
/// Programs and their heaps stay below this. Shared memory follows,
/// then the stack.
const USER_MAX: u64 = 0x6000_0000_0000;
const SHARED_MAX: u64 = 0x7000_0000_0000;
const MAX_REGIONS: usize = 128;
pub const STACK_TOP: u64 = 0x7FFF_FFFF_0000;
const STACK_SIZE: u64 = 1 << 20;

struct Region {
    start: u64,
    end: u64,
    write: bool,
    exec: bool,
    shared: Option<Arc<SharedMemory>>,
}

pub struct UserMemory {
    root: u64,
    regions: Vec<Region>,
    /// End of the heap, which grows up from the end of the program.
    heap_end: u64,
    pages: usize,
    max_pages: usize,
}

impl UserMemory {
    pub fn new(max_pages: usize) -> Result<Self, Errno> {
        let root = paging::new_root().ok_or(Errno::NoMemory)?;
        let stack = Region { start: STACK_TOP - STACK_SIZE, end: STACK_TOP, write: true, exec: false, shared: None };
        Ok(Self { root, regions: alloc::vec![stack], heap_end: USER_MIN, pages: 0, max_pages })
    }
    pub fn root(&self) -> u64 {
        self.root
    }
    pub fn pages(&self) -> usize {
        self.pages
    }

    /// Reserve a range for a program segment. No page is ever both writable
    /// and executable.
    pub fn add_segment(&mut self, start: u64, size: u64, write: bool, exec: bool) -> Result<(), Errno> {
        let end = start.checked_add(size).filter(|&e| e <= USER_MAX).ok_or(Errno::NotExecutable)?;
        let (start, end) = (page_down(start), page_up(end));
        let overlaps = self.regions.iter().any(|r| start < r.end && end > r.start);
        if start < USER_MIN || overlaps || (write && exec) {
            return Err(Errno::NotExecutable);
        }
        self.regions.push(Region { start, end, write, exec, shared: None });
        self.heap_end = self.heap_end.max(end);
        Ok(())
    }

    pub fn grow_heap(&mut self, bytes: u64) -> Result<u64, Errno> {
        let old = self.heap_end;
        if bytes == 0 {
            return Ok(old);
        }
        let end = old.checked_add(bytes).filter(|&e| e <= USER_MAX).ok_or(Errno::NoMemory)?;
        let end = page_up(end);
        // Refuse now what could never be backed later.
        if self.pages as u64 + (end - old) / PAGE > self.max_pages as u64 {
            return Err(Errno::Quota);
        }
        match self.regions.iter_mut().find(|r| r.end == old && r.write && r.shared.is_none()) {
            Some(r) => r.end = end,
            None => self.regions.push(Region { start: old, end, write: true, exec: false, shared: None }),
        }
        self.heap_end = end;
        Ok(old)
    }

    /// Back `va` with a zeroed page if the process is entitled to one.
    pub fn fault_in(&mut self, va: u64, write: bool) -> Result<u64, Errno> {
        let r = self.regions.iter().find(|r| (r.start..r.end).contains(&va)).ok_or(Errno::Fault)?;
        // Shared memory is mapped completely from the start.
        if write && !r.write || r.shared.is_some() {
            return Err(Errno::Fault);
        }
        let mut flags = paging::USER;
        if r.write {
            flags |= paging::WRITE;
        }
        if !r.exec {
            flags |= paging::NO_EXEC;
        }
        if self.pages >= self.max_pages {
            return Err(Errno::Quota);
        }
        let phys = frame::alloc().ok_or(Errno::NoMemory)?;
        if let Err(e) = paging::map(self.root, page_down(va), phys, flags) {
            frame::free(phys, 1);
            return Err(e);
        }
        self.pages += 1;
        Ok(phys)
    }

    /// Make all of a shared memory object visible. Counts toward the page quota,
    /// except for the screen and devices, which are not RAM.
    pub fn map_shared(&mut self, memory: Arc<SharedMemory>) -> Result<u64, Errno> {
        let n = memory.pages();
        let counted = if memory.is_ram() { n } else { 0 };
        if self.pages + counted > self.max_pages || self.regions.len() >= MAX_REGIONS {
            return Err(Errno::Quota);
        }
        // The first gap that fits. Reusing addresses keeps the page tables
        // from growing forever in a program that maps and unmaps a lot.
        let mut taken: Vec<_> = self.regions.iter().filter(|r| r.shared.is_some()).map(|r| (r.start, r.end)).collect();
        taken.sort_unstable();
        let (mut start, size) = (USER_MAX, n as u64 * PAGE);
        for (from, to) in taken {
            if start + size + PAGE <= from {
                break;
            }
            start = to + PAGE; // leave a page free, to catch overruns
        }
        let end = start + size;
        if end >= SHARED_MAX {
            return Err(Errno::NoMemory);
        }
        let flags = paging::USER | paging::WRITE | paging::NO_EXEC | paging::SHARED | memory.page_flags();
        self.pages += counted;
        self.regions.push(Region { start, end, write: true, exec: false, shared: Some(memory.clone()) });
        for i in 0..n {
            if let Err(e) = paging::map(self.root, start + i as u64 * PAGE, memory.page(i), flags) {
                let _ = self.unmap_shared(start);
                return Err(e);
            }
        }
        Ok(start)
    }
    /// Only for the current process: other CPUs' or tasks' caches do not matter.
    pub fn unmap_shared(&mut self, start: u64) -> Result<(), Errno> {
        let i = self.regions.iter().position(|r| r.start == start && r.shared.is_some()).ok_or(Errno::Invalid)?;
        let r = self.regions.swap_remove(i);
        (r.start..r.end).step_by(PAGE as usize).for_each(|va| paging::unmap(self.root, va));
        if r.shared.is_some_and(|m| m.is_ram()) {
            self.pages -= ((r.end - r.start) / PAGE) as usize;
        }
        Ok(())
    }

    /// Visit user memory page by page through the direct map.
    /// `f` receives a kernel pointer, the offset into the range, and a length.
    fn each_page(
        &mut self, va: u64, len: usize, write: Option<bool>, mut f: impl FnMut(*mut u8, usize, usize),
    ) -> Result<(), Errno> {
        va.checked_add(len as u64).filter(|&e| e <= STACK_TOP).ok_or(Errno::Fault)?;
        let mut done = 0;
        while done < len {
            let at = va + done as u64;
            let phys = match paging::lookup(self.root, page_down(at)) {
                // Device registers are no place for the kernel to copy from or
                // to, and may lie outside the direct map.
                Some((_, flags)) if flags & paging::UNCACHED != 0 => return Err(Errno::Fault),
                Some((_, flags)) if write == Some(true) && flags & paging::WRITE == 0 => return Err(Errno::Fault),
                Some((phys, _)) => phys,
                None => self.fault_in(at, write == Some(true))?,
            };
            let offset = (at % PAGE) as usize;
            let n = (PAGE as usize - offset).min(len - done);
            f(unsafe { phys_to_ptr::<u8>(phys).add(offset) }, done, n);
            done += n;
        }
        Ok(())
    }

    pub fn copy_in(&mut self, va: u64, buf: &mut [u8]) -> Result<(), Errno> {
        self.each_page(va, buf.len(), Some(false), |p, at, n| unsafe {
            p.copy_to_nonoverlapping(buf[at..at + n].as_mut_ptr(), n)
        })
    }
    pub fn copy_out(&mut self, va: u64, data: &[u8]) -> Result<(), Errno> {
        self.each_page(va, data.len(), Some(true), |p, at, n| unsafe {
            p.copy_from_nonoverlapping(data[at..at + n].as_ptr(), n)
        })
    }
    /// Like `copy_out`, but may fill read-only segments. For the loader only.
    pub fn load(&mut self, va: u64, data: &[u8]) -> Result<(), Errno> {
        self.each_page(va, data.len(), None, |p, at, n| unsafe {
            p.copy_from_nonoverlapping(data[at..at + n].as_ptr(), n)
        })
    }
}

impl Drop for UserMemory {
    fn drop(&mut self) {
        paging::free_user_half(self.root);
    }
}
