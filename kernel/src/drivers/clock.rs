//! The battery-backed clock. It only knows what time it was set to, not which
//! time zone that was.
use super::{CharDevice, Device, DeviceId, DeviceInfo, Driver, Probe};
use crate::arch::{inb, outb};
use crate::sync::SpinLock;
use abi::Errno;
use alloc::{format, sync::Arc};

/// Reading takes an access to each of the two ports.
struct Clock(SpinLock<()>);

fn register(n: u8) -> u8 {
    unsafe {
        outb(0x70, n);
        inb(0x71)
    }
}

impl CharDevice for Clock {
    /// "2027-01-01 13:05:09\n"
    fn read(&self, buf: &mut [u8]) -> Result<usize, Errno> {
        let _ports = self.0.lock();
        let fields = || [9, 8, 7, 4, 2, 0].map(register);
        let busy = || register(0x0A) & 0x80 != 0;
        // Read until two readings agree, so as not to see half an update.
        let mut now = fields();
        for _ in 0..100 {
            let again = fields();
            if again == now && !busy() {
                break;
            }
            now = again;
        }
        let format = register(0x0B);
        let afternoon = format & 2 == 0 && now[3] & 0x80 != 0;
        now[3] &= 0x7F;
        if format & 4 == 0 {
            now = now.map(|v| (v >> 4) * 10 + (v & 15));
        }
        if format & 2 == 0 {
            now[3] = now[3] % 12 + if afternoon { 12 } else { 0 };
        }
        let [y, mo, d, h, mi, s] = now;
        let text = format!("20{y:02}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}\n");
        Ok(crate::fs::read_slice(text.as_bytes(), 0, buf))
    }
    fn write(&self, _: &[u8]) -> Result<usize, Errno> {
        Err(Errno::Denied)
    }
}

pub struct ClockDriver;
impl Driver for ClockDriver {
    fn name(&self) -> &'static str {
        "clock"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        matches!(info.id, DeviceId::Platform("clock"))
    }
    fn probe(&self, _: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        ctx.claim_ports(0x70..0x72)?;
        ctx.add_device("clock", Device::Char(Arc::new(Clock(SpinLock::new(())))));
        Ok(())
    }
}
