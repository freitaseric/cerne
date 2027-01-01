//! IDT, legacy interrupt controller and timer, and the single trap handler.
use super::{inb, outb, segments, TrapFrame};
use crate::sync::{IrqGuard, SpinLock};
use crate::{sched, syscall};
use alloc::{boxed::Box, vec::Vec};
use core::arch::asm;

pub const TICKS_PER_SEC: u64 = 250;
const IRQ_BASE: u64 = 32;
const TIMER_IRQ: u8 = 0;

extern "C" {
    static isr_table: [u64; 49];
}

static IDT: SpinLock<[[u64; 2]; 256]> = SpinLock::new([[0; 2]; 256]);

type Handler = Box<dyn Fn() + Send + Sync>;
static HANDLERS: SpinLock<[Vec<Handler>; 16]> = SpinLock::new([const { Vec::new() }; 16]);

pub fn init() {
    let mut idt = IDT.lock();
    for (i, &addr) in unsafe { &isr_table }.iter().enumerate() {
        let vector = if i == 48 { 0x80 } else { i };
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

pub fn mask(irq: u8) {
    let _irq = IrqGuard::new();
    let port = if irq >= 8 { 0xA1 } else { 0x21 };
    unsafe { outb(port, inb(port) | 1 << (irq % 8)) };
}
pub fn unmask(irq: u8) {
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

/// Attach a handler to a hardware interrupt line. Lines can be shared.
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
    if is_spurious(irq) {
        return;
    }
    if irq == TIMER_IRQ {
        sched::timer_tick();
    }
    for handler in &HANDLERS.lock()[irq as usize] {
        handler();
    }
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
        v @ IRQ_BASE..48 => hardware_interrupt((v - IRQ_BASE) as u8),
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
