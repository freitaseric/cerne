//! 16550 serial port: the system console.
use super::{CharDevice, Device, DeviceId, DeviceInfo, Driver, Probe};
use crate::arch::{inb, outb};
use crate::display;
use crate::sync::{SpinLock, WaitQueue};
use abi::{Errno, FOREVER};
use alloc::{collections::VecDeque, sync::Arc};
use core::fmt::{self, Write};
use core::ops::Range;

const BASE: u16 = 0x3F8;
const IRQ: u8 = 4;
pub const PORTS: Range<u16> = BASE..BASE + 8;
const INPUT_LIMIT: usize = 1024;

/// Basic setup, usable for kernel messages long before drivers exist.
pub fn early_init() {
    for (reg, v) in [(1, 0), (3, 0x80), (0, 1), (1, 0), (3, 3), (2, 0xC7), (4, 0x0B)] {
        unsafe { outb(BASE + reg, v) }; // 115200 baud, 8N1, FIFOs on
    }
}

fn put(byte: u8) {
    unsafe {
        // Bounded, so that a machine without a serial port still boots.
        for _ in 0..100_000 {
            if inb(BASE + 5) & 0x20 != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        outb(BASE, byte);
    }
}
fn put_text(bytes: &[u8]) {
    for &b in bytes {
        if b == b'\n' {
            put(b'\r');
        }
        put(b);
    }
}

/// Serial port and screen
struct Log;
impl Write for Log {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        put_text(s.as_bytes());
        display::log_text(s.as_bytes());
        Ok(())
    }
}
struct LastWords;
impl Write for LastWords {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        put_text(s.as_bytes());
        display::panic_text(s.as_bytes());
        Ok(())
    }
}
/// Keeps lines whole.
static OUTPUT: SpinLock<Log> = SpinLock::new(Log);

pub fn log(args: fmt::Arguments) {
    let ms = crate::sched::uptime_ms();
    let _ = writeln!(OUTPUT.lock(), "[{:>4}.{:03}] {args}", ms / 1000, ms % 1000);
}
/// For panics: ignores the lock, whose holder may be what panicked.
pub fn log_unlocked(args: fmt::Arguments) {
    let _ = writeln!(LastWords, "\n{args}");
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::drivers::serial::log(format_args!($($t)*)) };
}

pub struct SerialDriver;

struct Console {
    input: SpinLock<VecDeque<u8>>,
    readers: WaitQueue,
}

impl Console {
    fn interrupt(&self) {
        while unsafe { inb(BASE + 5) } & 1 != 0 {
            let b = unsafe { inb(BASE) };
            let mut input = self.input.lock();
            if input.len() < INPUT_LIMIT {
                input.push_back(b);
            }
        }
        self.readers.wake_all();
    }
}

impl CharDevice for Console {
    fn read(&self, buf: &mut [u8]) -> Result<usize, Errno> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.readers.wait_limited(FOREVER, true, || {
            let mut input = self.input.lock();
            let n = input.len().min(buf.len());
            input.drain(..n).zip(buf.iter_mut()).for_each(|(b, out)| *out = b);
            (n > 0).then_some(n)
        })
    }
    fn queue(&self) -> Option<&WaitQueue> {
        Some(&self.readers)
    }
    fn is_ready(&self) -> bool {
        !self.input.lock().is_empty()
    }
    fn write(&self, data: &[u8]) -> Result<usize, Errno> {
        // Small pieces, because the lock keeps interrupts off.
        for piece in data.chunks(64) {
            let _port = OUTPUT.lock();
            put_text(piece);
        }
        Ok(data.len())
    }
}

impl Driver for SerialDriver {
    fn name(&self) -> &'static str {
        "serial16550"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        matches!(info.id, DeviceId::Platform("serial"))
    }
    fn probe(&self, _: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        ctx.claim_ports(PORTS)?;
        // The scratch register keeps what is written to it, if it exists.
        // Many virtual machines have no serial port.
        unsafe {
            outb(BASE + 7, 0x5A);
            if inb(BASE + 7) != 0x5A {
                return Err(Errno::NotFound);
            }
        }
        let console = Arc::new(Console {
            input: SpinLock::new(VecDeque::with_capacity(INPUT_LIMIT)),
            readers: WaitQueue::new(),
        });
        let handler = console.clone();
        ctx.on_interrupt(IRQ, move || handler.interrupt());
        ctx.add_device("console", Device::Char(console));
        unsafe { outb(BASE + 1, 1) }; // interrupt on received data
        Ok(())
    }
}
