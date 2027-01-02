//! The kernel's part of the keyboard and mouse driver. The process
//! user/src/bin/ps2.rs handles the controller.
use super::{input, service, DeviceId, DeviceInfo, Driver, Probe};
use crate::arch::inb;
use abi::Errno;
use alloc::vec;

const PORTS: [u16; 2] = [0x60, 0x64];
const IRQS: [u8; 2] = [1, 12];

pub struct Ps2Driver;
impl Driver for Ps2Driver {
    fn name(&self) -> &'static str {
        "ps2"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        matches!(info.id, DeviceId::Platform("ps2"))
    }
    fn probe(&self, _: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        for p in PORTS {
            ctx.claim_ports(p..p + 1)?;
        }
        if unsafe { inb(PORTS[1]) } == 0xFF {
            return Err(Errno::NotFound); // nothing there: the computer has only USB
        }
        let grants = service::Grants {
            ports: PORTS.map(|p| p..p + 1).to_vec(),
            irqs: IRQS.to_vec(),
            handles: vec![input::events()?],
            ..Default::default()
        };
        service::Service::start("ps2", "/bin/ps2", grants, 1000).map(drop)
    }
}
