//! The programs' heap: one free list per power of two. Blocks are never given
//! back to the kernel, and untouched parts cost no memory.
use crate::grow_heap;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::null_mut;

const SMALLEST: u32 = 4; // 16 bytes
const CLASSES: usize = 24;
/// Small blocks are cut from chunks of this size.
const CHUNK: usize = 1 << 16;

struct Heap(UnsafeCell<[*mut u8; CLASSES]>);
// Programs have a single thread.
unsafe impl Sync for Heap {}

#[global_allocator]
static HEAP: Heap = Heap(UnsafeCell::new([null_mut(); CLASSES]));

fn class(l: &Layout) -> usize {
    let size = l.size().max(l.align()).max(1 << SMALLEST);
    (size.next_power_of_two().trailing_zeros() - SMALLEST) as usize
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let class = class(&l);
        if class >= CLASSES || l.align() > 4096 {
            return null_mut();
        }
        let list = &mut (*self.0.get())[class];
        if list.is_null() {
            let size = 1usize << (class as u32 + SMALLEST);
            // The heap grows by whole pages, so chunks are page-aligned.
            let Ok(base) = grow_heap(size.max(CHUNK) as u64) else { return null_mut() };
            if size >= CHUNK {
                return base;
            }
            for at in (0..CHUNK).step_by(size) {
                let block = base.add(at);
                (block as *mut *mut u8).write(*list);
                *list = block;
            }
        }
        let block = *list;
        *list = (block as *mut *mut u8).read();
        block
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let list = &mut (*self.0.get())[class(&l)];
        (p as *mut *mut u8).write(*list);
        *list = p;
    }
}
