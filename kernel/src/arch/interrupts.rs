//! IDT, interrupt controllers, timer, and the single trap handler.
//!
//! Interrupt numbers below 16 are lines of the legacy controller (PIC), which
//! serves the timer and old devices. `MESSAGES` are interrupts that PCI devices
//! send as messages (MSI) to the CPU's own controller, the local APIC.
use super::{inb, outb, segments, TrapFrame};
use crate::drivers::service;
use crate::mm::paging;
use crate::sync::{IrqGuard, SpinLock};
use crate::{sched, syscall};
use alloc::{boxed::Box, vec::Vec};
use core::arch::asm;
use core::ops::Range;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const TICKS_PER_SEC: u64 = 250;
const IRQ_BASE: u64 = 32;
const TIMER_IRQ: u8 = 0;
pub const MESSAGES: Range<u8> = 16..47;
/// The local APIC's "never mind". Needs no answer.
const SPURIOUS: u64 = 79;

extern "C" {
    static isr_table: [u64; 81];
}

static IDT: SpinLock<[[u64; 2]; 256]> = SpinLock::new([[0; 2]; 256]);

type Handler = Box<dyn Fn() + Send + Sync>;
static HANDLERS: SpinLock<[Vec<Handler>; 16]> = SpinLock::new([const { Vec::new() }; 16]);

pub fn init() {
    let mut idt = IDT.lock();
    for (i, &addr) in unsafe { &isr_table }.iter().enumerate() {
        let vector = if i == 80 { 0x80 } else { i };
        let ist = match vector {
            8 => 1,
            2 => 2,
            _ => 0u64,
        };
        let dpl = if vector == 0x80 { 3u64 } else { 0 };
        idt[vector] = [
            addr & 0xFFFF
                | segments::KERNEL_CODE << 16
                | ist << 32
                | (0x8E | dpl << 5) << 40
                | (addr >> 16 & 0xFFFF) << 48,
            addr >> 32,
        ];
    }
    #[repr(C, packed)]
    struct Pointer(u16, u64);
    let p = Pointer(4095, idt.as_ptr() as u64);
    unsafe {
        asm!("lidt [{}]", in(reg) &p);
        // Move the PIC off the CPU exception vectors, with every line masked.
        for (port, v) in [
            (0x20, 0x11), (0xA0, 0x11), (0x21, IRQ_BASE as u8), (0xA1, IRQ_BASE as u8 + 8),
            (0x21, 4), (0xA1, 2), (0x21, 1), (0xA1, 1), (0x21, 0xFF), (0xA1, 0xFF),
        ] {
            outb(port, v);
            outb(0x80, 0); // brief delay for old hardware
        }
        let divisor = (1_193_182 / TICKS_PER_SEC) as u16;
        outb(0x43, 0x34);
        outb(0x40, divisor as u8);
        outb(0x40, (divisor >> 8) as u8);
    }
    unmask(TIMER_IRQ);
}

/// Where the local APIC's registers are mapped, or 0 if the firmware put it into
/// the mode in which they are model-specific registers instead (x2APIC).
static APIC: AtomicU64 = AtomicU64::new(0);

fn apic_write(register: u32, v: u32) {
    unsafe {
        match APIC.load(Relaxed) {
            0 => super::write_msr(0x800 + register / 16, v as u64),
            base => ((base + register as u64) as *mut u32).write_volatile(v),
        }
    }
}

/// Get ready for `MESSAGES`. The PIC keeps working, through the local APIC.
pub fn enable_messages() -> Result<(), abi::Errno> {
    const BASE: u32 = 0x1B;
    let _irq = IrqGuard::new();
    unsafe {
        let base = super::read_msr(BASE) | 1 << 11; // on
        super::write_msr(BASE, base);
        if base & 1 << 10 == 0 {
            APIC.store(paging::map_device(base & 0xF_FFFF_FFFF_F000)?, Relaxed);
        }
    }
    apic_write(0xF0, 0x100 | SPURIOUS as u32); // first: while off, all else is masked
    apic_write(0x80, 0); // accept every priority
    apic_write(0x320, 1 << 16); // its timer, which the firmware may have used
    apic_write(0x370, 1 << 16); // its error interrupt
    apic_write(0x350, 0x700); // input 0: the PIC
    apic_write(0x360, 0x400); // input 1: non-maskable interrupts
    Ok(())
}

/// What a device has to write, and where, to raise interrupt `irq`.
pub fn message(irq: u8) -> (u32, u32) {
    let id = core::arch::x86_64::__cpuid(1).ebx >> 24;
    (0xFEE0_0000 | id << 12, IRQ_BASE as u32 + irq as u32)
}

/// Messages need no masking: each is sent once.
pub fn mask(irq: u8) {
    if irq >= 16 {
        return;
    }
    let _irq = IrqGuard::new();
    let port = if irq >= 8 { 0xA1 } else { 0x21 };
    unsafe { outb(port, inb(port) | 1 << (irq % 8)) };
}
pub fn unmask(irq: u8) {
    if irq >= 16 {
        return;
    }
    let _irq = IrqGuard::new();
    unsafe {
        if irq >= 8 {
            outb(0xA1, inb(0xA1) & !(1 << (irq - 8)));
            outb(0x21, inb(0x21) & !(1 << 2));
        } else {
            outb(0x21, inb(0x21) & !(1 << irq));
        }
    }
}

/// Attach a handler to a line of the PIC. Lines can be shared. Interrupts also go
/// to the driver processes that asked for them, without a handler.
/// Handlers run with interrupts off: they must be short and never block.
pub fn register(irq: u8, handler: Handler) {
    HANDLERS.lock()[irq as usize].push(handler);
    unmask(irq);
}

/// The PIC reports a line that went away as IRQ 7 or 15.
fn is_spurious(irq: u8) -> bool {
    let port = match irq {
        7 => 0x20,
        15 => 0xA0,
        _ => return false,
    };
    unsafe {
        outb(port, 0x0B); // read the in-service register
        let spurious = inb(port) & 0x80 == 0;
        outb(port, 0x0A);
        if spurious && irq == 15 {
            outb(0x20, 0x20);
        }
        spurious
    }
}

fn hardware_interrupt(irq: u8) {
    if MESSAGES.contains(&irq) {
        service::interrupt(irq);
        apic_write(0xB0, 0); // done
        return;
    }
    if is_spurious(irq) {
        return;
    }
    if irq == TIMER_IRQ {
        sched::timer_tick();
    }
    for handler in &HANDLERS.lock()[irq as usize] {
        handler();
    }
    service::interrupt(irq);
    unsafe {
        if irq >= 8 {
            outb(0xA0, 0x20);
        }
        outb(0x20, 0x20);
    }
}

const PAGE_FAULT: u64 = 14;

#[no_mangle]
extern "C" fn trap_handler(frame: &mut TrapFrame) {
    match frame.vector {
        0x80 => syscall::handle(frame),
        SPURIOUS => {}
        v @ IRQ_BASE..SPURIOUS => hardware_interrupt((v - IRQ_BASE) as u8),
        v if frame.from_user() => {
            let address = super::fault_address();
            // Bit 0 clear: the page is simply absent, so it may be one we
            // promised but have not allocated yet.
            let resolved = v == PAGE_FAULT
                && frame.error & 1 == 0
                && sched::current().with_memory(|m| m.fault_in(address, frame.error & 2 != 0)).is_ok();
            if !resolved {
                let t = sched::current();
                crate::log!(
                    "killed {} (pid {}): {} at {:#x}, address {:#x}",
                    t.name, t.pid, exception_name(v), frame.rip, if v == PAGE_FAULT { address } else { 0 }
                );
                drop(t);
                super::enable_interrupts();
                sched::exit(abi::KILLED + v as i64);
            }
        }
        v => panic!(
            "{} in kernel mode at {:#x}, error {:#x}, address {:#x}, rsp {:#x}",
            exception_name(v), frame.rip, frame.error, super::fault_address(), frame.rsp
        ),
    }
    // Interrupts were on in the interrupted code, so it holds no spinlock and
    // can safely be paused here. This is what makes the kernel preemptible.
    if frame.rflags & 0x200 != 0 {
        super::disable_interrupts();
        sched::reschedule_if_needed();
        // Nothing of this task's is on the kernel stack but this frame, so it
        // can end here. The timer brings even an endless loop to this point.
        if frame.from_user() && sched::current_killed() {
            super::enable_interrupts();
            sched::exit(abi::KILLED_ON_REQUEST);
        }
    }
}

fn exception_name(v: u64) -> &'static str {
    match v {
        0 => "divide error",
        2 => "non-maskable interrupt",
        3 => "breakpoint",
        6 => "invalid instruction",
        8 => "double fault (kernel stack overflow?)",
        13 => "protection violation",
        14 => "page fault",
        16 | 19 => "floating-point error",
        _ => "CPU exception",
    }
}
