//! Kernel heap: free lists for sizes 16..=2048, whole frames above that.
//! Frames used for small sizes stay with their size class.
use super::{frame, phys_to_ptr, DIRECT_MAP, PAGE};
use crate::sync::SpinLock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

const CLASSES: usize = 8;

struct Free(*mut Free);
struct Lists([*mut Free; CLASSES]);
unsafe impl Send for Lists {}

struct Heap(SpinLock<Lists>);

#[global_allocator]
static HEAP: Heap = Heap(SpinLock::new(Lists([null_mut(); CLASSES])));

enum Kind {
    Small(usize),
    Frames(usize),
}
fn classify(l: &Layout) -> Kind {
    let size = l.size().max(l.align()).max(16);
    if size <= 2048 {
        Kind::Small(size.next_power_of_two().trailing_zeros() as usize - 4)
    } else {
        Kind::Frames(size.div_ceil(PAGE as usize))
    }
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.align() > PAGE as usize {
            return null_mut();
        }
        match classify(&l) {
            Kind::Frames(n) => frame::alloc_contiguous(n).map_or(null_mut(), phys_to_ptr),
            Kind::Small(class) => {
                let mut lists = self.0.lock();
                if lists.0[class].is_null() {
                    let Some(f) = frame::alloc() else { return null_mut() };
                    let base: *mut u8 = phys_to_ptr(f);
                    for off in (0..PAGE as usize).step_by(16 << class) {
                        let node = base.add(off) as *mut Free;
                        node.write(Free(lists.0[class]));
                        lists.0[class] = node;
                    }
                }
                let node = lists.0[class];
                lists.0[class] = (*node).0;
                node as *mut u8
            }
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        match classify(&l) {
            Kind::Frames(n) => frame::free(p as u64 - DIRECT_MAP, n),
            Kind::Small(class) => {
                let mut lists = self.0.lock();
                let node = p as *mut Free;
                node.write(Free(lists.0[class]));
                lists.0[class] = node;
            }
        }
    }
}
