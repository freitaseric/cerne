//! Driver for "edu", a device in QEMU that exists for learning, and the test of
//! what the kernel offers to drivers. Used only by tests/features/drivers.py.
//!
//! The device has a buffer of 4 KiB and copies between it and the computer's
//! memory, which takes it 100 ms. That leaves time to kill the driver meanwhile.
#![no_std]
#![no_main]

extern crate alloc;

mod test;

use user::driver::{answer, next, Device, Dma, Event, Registers};
use user::*;

entry!(main);

/// data: up to 4 KiB, sent through the device and back into the answer
const COPY: u32 = 1;
/// handles[0]: memory. The device's buffer is going to be written to its first
/// page; the answer comes at once.
const INTO: u32 = 2;
/// Answer: number of interrupts, 1 if a transfer is running, process number
const STATE: u32 = 3;
/// args[0]: how
const CRASH: u32 = 4;

// Registers, and where the buffer is for transfers
const INTERRUPTS: usize = 0x24;
const ACKNOWLEDGE: usize = 0x64;
const FROM: usize = 0x80;
const TO: usize = 0x88;
const COUNT: usize = 0x90;
const COMMAND: usize = 0x98;
const BUFFER: u64 = 0x40000;
/// Bits of COMMAND
const START: u64 = 1;
const TO_MEMORY: u64 = 2;
const INTERRUPT: u64 = 4;

/// The only BAR's descriptor
const BAR_FD: u64 = DRIVER_FD + 1;

fn main(args: &str) -> i64 {
    if args.starts_with("pci=") {
        drive(args)
    } else {
        test::main(args)
    }
}

fn start(r: &Registers, from: u64, to: u64, direction: u64) {
    r.write64(FROM, from);
    r.write64(TO, to);
    r.write64(COUNT, 4096);
    r.write64(COMMAND, START | direction | INTERRUPT);
}

/// What to do when the running transfer ends
enum Running {
    /// The first half of a COPY of this many bytes
    Out(u64, usize),
    Back(u64, usize),
    Into,
}

fn drive(args: &str) -> i64 {
    let r = Device::new(args).registers(0).unwrap();
    // This is the reset: an earlier instance may have left a transfer running,
    // and the device has no way to cancel it.
    while r.read64(COMMAND) & START != 0 {
        sleep_ms(2);
    }
    r.write32(ACKNOWLEDGE, r.read32(INTERRUPTS));
    let dma = Dma::new(1).unwrap();
    check_limits();

    let mut running = None;
    let mut interrupts = 0;
    let mut buf = alloc::vec![0; MAX_MESSAGE];
    let mut m = message(0, [0; 3], &mut buf, 0);
    m.accept = 1;
    loop {
        let token = match next(&mut m, FOREVER) {
            Event::Interrupt => {
                r.write32(ACKNOWLEDGE, r.read32(INTERRUPTS));
                interrupts += 1;
                running = match running {
                    Some(Running::Out(token, len)) => {
                        dma.store(0, &[0; 4096]);
                        start(&r, BUFFER, dma.address(0), TO_MEMORY);
                        Some(Running::Back(token, len))
                    }
                    Some(Running::Back(token, len)) => {
                        let mut data = [0; 4096];
                        dma.load(0, &mut data[..len]);
                        let _ = answer(token, Ok([0; 3]), &data[..len]);
                        None
                    }
                    _ => None,
                };
                continue;
            }
            Event::Request(token) => token,
            Event::Timeout => continue,
        };
        let result = match m.op {
            STATE => Ok([interrupts, running.is_some() as u64, pid()]),
            COPY | INTO if running.is_some() => Err(Errno::Busy),
            COPY if m.len <= 4096 => {
                dma.store(0, &buf[..m.len as usize]);
                start(&r, dma.address(0), BUFFER, 0);
                running = Some(Running::Out(token, m.len as usize));
                continue; // the answer comes later
            }
            INTO => dma_address(m.handles[0], 0).map(|to| {
                start(&r, BUFFER, to, TO_MEMORY);
                running = Some(Running::Into);
                [0; 3]
            }),
            CRASH => {
                let registers = map_memory(BAR_FD, 0).unwrap();
                match m.args[0] {
                    0 => panic!("asked to panic"),
                    1 => unsafe { core::mem::transmute::<*mut u8, extern "C" fn()>(registers)() },
                    _ => unsafe { registers.add(r.size()).write_volatile(0) },
                }
                Ok([0; 3]) // the kernel should have ended us
            }
            _ => Err(Errno::Invalid),
        };
        if m.handles[0] != NO_HANDLE {
            let _ = close(m.handles[0]);
        }
        let _ = answer(token, result, &[]);
    }
}

/// What even a driver must not do
fn check_limits() {
    let memory = create_memory(8192).unwrap();
    assert!(dma_address(memory, 1).unwrap() % 4096 == 0);
    assert_eq!(dma_address(memory, 2), Err(Errno::Invalid));
    assert_eq!(dma_address(memory, u64::MAX), Err(Errno::Invalid));
    assert_eq!(dma_address(BAR_FD, 0), Err(Errno::Invalid));
    assert_eq!(dma_address(1, 0), Err(Errno::BadFd));
    assert_eq!(dma_address(99, 0), Err(Errno::BadFd));
    close(memory).unwrap();
    // The kernel does not touch registers for us, and nobody else gets them.
    let registers = map_memory(BAR_FD, 0).unwrap();
    assert_eq!(syscall(Sys::Write, [1, registers as u64, 8, 0]), Err(Errno::Fault));
    let zero = open("/dev/zero", O_READ).unwrap();
    assert_eq!(syscall(Sys::Read, [zero, registers as u64, 8, 0]), Err(Errno::Fault));
    close(zero).unwrap();
    let mut m = message(0, [0; 3], &mut [], 0);
    m.handles[0] = BAR_FD;
    assert_eq!(reply(DRIVER_FD, 0, &m), Err(Errno::Denied));
    unsafe { unmap_memory(registers).unwrap() };
}
