//! Memory: physical frames -> page tables -> kernel heap and user memory.
pub mod frame;
pub mod heap;
pub mod kstack;
pub mod paging;
pub mod shared;
pub mod user;

pub const PAGE: u64 = 4096;
/// All physical memory (first 4 GiB) is visible to the kernel from here.
pub const DIRECT_MAP: u64 = 0xFFFF_8000_0000_0000;
pub const KERNEL_BASE: u64 = 0xFFFF_FFFF_8000_0000;
pub const MAX_PHYS: u64 = 4 << 30;

pub fn phys_to_ptr<T>(phys: u64) -> *mut T {
    debug_assert!(phys < MAX_PHYS);
    (DIRECT_MAP + phys) as *mut T
}
pub fn page_down(a: u64) -> u64 {
    a & !(PAGE - 1)
}
pub fn page_up(a: u64) -> u64 {
    (a + PAGE - 1) & !(PAGE - 1)
}
