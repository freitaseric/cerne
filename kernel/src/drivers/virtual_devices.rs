//! Devices without hardware: /dev/null and /dev/zero. Also /dev/input, which
//! belongs to several drivers.
use super::{input, CharDevice, Device, DeviceId, DeviceInfo, Driver, Probe};
use abi::Errno;
use alloc::sync::Arc;

pub struct Null;
struct Zero;

impl CharDevice for Null {
    fn read(&self, _: &mut [u8]) -> Result<usize, Errno> {
        Ok(0)
    }
    fn write(&self, data: &[u8]) -> Result<usize, Errno> {
        Ok(data.len())
    }
}
impl CharDevice for Zero {
    fn read(&self, buf: &mut [u8]) -> Result<usize, Errno> {
        buf.fill(0);
        Ok(buf.len())
    }
    fn write(&self, data: &[u8]) -> Result<usize, Errno> {
        Ok(data.len())
    }
}

pub struct VirtualDriver;
impl Driver for VirtualDriver {
    fn name(&self) -> &'static str {
        "virtual"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        matches!(info.id, DeviceId::Platform("virtual"))
    }
    fn probe(&self, _: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        ctx.add_device("null", Device::Char(Arc::new(Null)));
        ctx.add_device("zero", Device::Char(Arc::new(Zero)));
        input::add(ctx);
        Ok(())
    }
}
