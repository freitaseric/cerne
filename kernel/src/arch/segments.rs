//! GDT and TSS. Segmentation is vestigial in long mode, but the CPU still takes
//! privilege levels from the GDT and kernel stack pointers from the TSS.
use core::arch::asm;
use core::cell::UnsafeCell;

pub const KERNEL_CODE: u64 = 0x08;
const KERNEL_DATA: u16 = 0x10;
pub const USER_DATA: u64 = 0x18 | 3;
pub const USER_CODE: u64 = 0x20 | 3;
const TSS_SELECTOR: u16 = 0x28;

#[repr(C, packed(4))]
struct Tss {
    _r0: u32,
    rsp: [u64; 3],
    _r1: u64,
    ist: [u64; 7],
    _r2: u64,
    _r3: u16,
    iomap: u16,
}

#[repr(C, align(16))]
struct Stack([u8; 16384]);

struct Tables {
    gdt: UnsafeCell<[u64; 7]>,
    tss: UnsafeCell<Tss>,
    fault_stack: UnsafeCell<Stack>,
    nmi_stack: UnsafeCell<Stack>,
}
// Written at boot and in the context switch only, with interrupts off, on the
// single CPU this kernel runs on.
unsafe impl Sync for Tables {}

static TABLES: Tables = Tables {
    gdt: UnsafeCell::new([0, 0x00AF9A000000FFFF, 0x00CF92000000FFFF, 0x00CFF2000000FFFF, 0x00AFFA000000FFFF, 0, 0]),
    tss: UnsafeCell::new(Tss { _r0: 0, rsp: [0; 3], _r1: 0, ist: [0; 7], _r2: 0, _r3: 0, iomap: 104 }),
    fault_stack: UnsafeCell::new(Stack([0; 16384])),
    nmi_stack: UnsafeCell::new(Stack([0; 16384])),
};

/// The stack the CPU switches to when an interrupt arrives in user mode.
pub fn set_kernel_stack(top: u64) {
    unsafe { (*TABLES.tss.get()).rsp[0] = top };
}

pub fn init() {
    unsafe {
        let tss = TABLES.tss.get();
        // Dedicated stacks, so that even a kernel stack overflow is reported.
        (*tss).ist[0] = TABLES.fault_stack.get().add(1) as u64;
        (*tss).ist[1] = TABLES.nmi_stack.get().add(1) as u64;

        let base = tss as u64;
        let gdt = &mut *TABLES.gdt.get();
        gdt[5] = 103 | (base & 0xFF_FFFF) << 16 | 0x89 << 40 | (base >> 24 & 0xFF) << 56;
        gdt[6] = base >> 32;

        #[repr(C, packed)]
        struct Pointer(u16, u64);
        let p = Pointer(55, gdt.as_ptr() as u64);
        asm!("lgdt [{}]", in(reg) &p);
        asm!(
            "push {code}", "lea {t}, [rip + 2f]", "push {t}", "retfq", "2:",
            "mov ss, {data:x}", "mov ds, {data:x}", "mov es, {data:x}",
            "ltr {tss:x}",
            code = const KERNEL_CODE, t = out(reg) _,
            data = in(reg) KERNEL_DATA, tss = in(reg) TSS_SELECTOR,
        );
    }
}
