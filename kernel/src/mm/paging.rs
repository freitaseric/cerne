//! Four-level page tables.
use super::{frame, page_down, phys_to_ptr, DIRECT_MAP, KERNEL_BASE, PAGE};
use crate::arch;
use crate::sync::SpinLock;
use abi::Errno;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const PRESENT: u64 = 1;
pub const WRITE: u64 = 1 << 1;
pub const USER: u64 = 1 << 2;
/// For device registers: every access reaches the device, in order.
pub const UNCACHED: u64 = 1 << 3 | 1 << 4;
/// Write-combining, see `arch::enable_write_combining`
pub const WRITE_COMBINING: u64 = 1 << 7;
/// Ignored by the CPU. Marks frames that belong to a `SharedMemory`, not to the
/// address space.
pub const SHARED: u64 = 1 << 9;
pub const NO_EXEC: u64 = 1 << 63;
const ADDR: u64 = 0x000F_FFFF_FFFF_F000;

pub type Table = [u64; 512];

unsafe extern "C" {
    static boot_pdpt_phys: Table;
    static mut boot_pds: [Table; 4];
    static __text_start: u8;
    static __rodata_start: u8;
    static __data_start: u8;
    static __kernel_end: u8;
}

/// Physical address of the kernel's own top-level table. The lock serializes
/// changes to the kernel half, which all address spaces share.
static KERNEL: SpinLock<u64> = SpinLock::new(0);

fn index(va: u64, level: u32) -> usize {
    (va >> (12 + 9 * level)) as usize & 511
}

/// The page-table entry for `va`, creating intermediate tables if asked to.
fn entry(root: u64, va: u64, create: bool) -> Option<*mut u64> {
    let mut table = root;
    for level in (1..4).rev() {
        let e = unsafe { phys_to_ptr::<u64>(table).add(index(va, level)) };
        let mut v = unsafe { *e };
        if v & PRESENT == 0 {
            if !create {
                return None;
            }
            let user = if va < DIRECT_MAP { USER } else { 0 };
            v = frame::alloc()? | PRESENT | WRITE | user;
            unsafe { *e = v };
        }
        table = v & ADDR;
    }
    Some(unsafe { phys_to_ptr::<u64>(table).add(index(va, 0)) })
}

pub fn map(root: u64, va: u64, phys: u64, flags: u64) -> Result<(), Errno> {
    let e = entry(root, va, true).ok_or(Errno::NoMemory)?;
    unsafe {
        assert!(*e & PRESENT == 0, "page {va:#x} mapped twice");
        *e = phys | flags | PRESENT;
    }
    Ok(())
}

/// (physical address, flags) of a mapped page
pub fn lookup(root: u64, va: u64) -> Option<(u64, u64)> {
    let v = unsafe { *entry(root, va, false)? };
    (v & PRESENT != 0).then_some((v & ADDR, v & !ADDR))
}

pub fn map_kernel(va: u64, phys: u64) -> Result<(), Errno> {
    map(*KERNEL.lock(), va, phys, WRITE | NO_EXEC)
}
/// Make one page of device registers visible to the kernel, for good.
/// `phys` may lie above MAX_PHYS. Returns its address.
pub fn map_device(phys: u64) -> Result<u64, Errno> {
    /// Far above the kernel stacks, in the same top-level entry.
    static NEXT: AtomicU64 = AtomicU64::new(super::kstack::BASE + (256 << 30));
    let va = NEXT.fetch_add(PAGE, Relaxed);
    map(*KERNEL.lock(), va, phys, WRITE | NO_EXEC | UNCACHED)?;
    Ok(va)
}
pub fn unmap_kernel(va: u64) -> Option<u64> {
    let root = KERNEL.lock();
    let e = entry(*root, va, false)?;
    let old = unsafe { e.replace(0) };
    arch::flush_page(va);
    (old & PRESENT != 0).then_some(old & ADDR)
}
/// Remove a page from the current address space. The caller deals with the frame.
pub fn unmap(root: u64, va: u64) {
    if let Some(e) = entry(root, va, false) {
        unsafe { *e = 0 };
        arch::flush_page(va);
    }
}
pub fn kernel_root() -> u64 {
    *KERNEL.lock()
}

/// A new top-level table with an empty user half and the shared kernel half.
pub fn new_root() -> Option<u64> {
    let root = frame::alloc()?;
    unsafe {
        phys_to_ptr::<u64>(root).add(256).copy_from_nonoverlapping(phys_to_ptr::<u64>(kernel_root()).add(256), 256);
    }
    Some(root)
}

/// Free every user page and table below `root`, and `root` itself.
pub fn free_user_half(root: u64) {
    fn free_level(table: u64, level: u32, count: usize) {
        for i in 0..count {
            let v = unsafe { *phys_to_ptr::<u64>(table).add(i) };
            if v & PRESENT != 0 {
                if level > 0 {
                    free_level(v & ADDR, level - 1, 512);
                } else if v & SHARED == 0 {
                    frame::free(v & ADDR, 1);
                }
            }
        }
        frame::free(table, 1);
    }
    free_level(root, 3, 256);
}

/// Replace the boot tables: kernel code read-only, data non-executable,
/// nothing mapped in the user half.
pub fn init() {
    let sym = |p: *const u8| p as u64;
    unsafe {
        let (text, rodata) = (sym(&raw const __text_start), sym(&raw const __rodata_start));
        let (data, end) = (sym(&raw const __data_start), sym(&raw const __kernel_end));
        let root = frame::alloc().expect("no memory for page tables");
        for (from, to, flags) in [(text, rodata, 0), (rodata, data, NO_EXEC), (data, end, WRITE | NO_EXEC)] {
            for va in (page_down(from)..to).step_by(PAGE as usize) {
                map(root, va, va - KERNEL_BASE, flags).expect("mapping the kernel");
            }
        }
        let top = phys_to_ptr::<u64>(root);
        *top.add(256) = (sym(&raw const boot_pdpt_phys as _) - KERNEL_BASE) | PRESENT | WRITE;
        // Address spaces copy the upper 256 entries once, so all of the
        // kernel's must exist before the first process does.
        *top.add(index(super::kstack::BASE, 3)) = frame::alloc().expect("page tables") | PRESENT | WRITE;

        arch::load_page_table(root);
        // The direct map shared its tables with the boot code mapping until now.
        let pds = &raw mut boot_pds as *mut u64;
        for i in 0..2048 {
            *pds.add(i) |= NO_EXEC;
        }
        arch::load_page_table(root);
        *KERNEL.lock() = root;
    }
}
