//! The kernel's part of the keyboard and mouse driver. The process
//! user/src/bin/ps2.rs handles the controller and sends events through a pipe,
//! which programs read as /dev/input.
use super::{service, CharDevice, Device, DeviceId, DeviceInfo, Driver, Probe};
use crate::file::{Handle, OpenFile};
use crate::fs::Node;
use crate::pipe;
use crate::sync::WaitQueue;
use abi::{Errno, O_WRITE};
use alloc::{string::String, sync::Arc, vec};

const PORTS: [u16; 2] = [0x60, 0x64];
const IRQS: [u8; 2] = [1, 12];

struct Input(pipe::Reader);
impl CharDevice for Input {
    fn read(&self, buf: &mut [u8]) -> Result<usize, Errno> {
        self.0.read_at(0, buf)
    }
    fn write(&self, _: &[u8]) -> Result<usize, Errno> {
        Err(Errno::Denied)
    }
    fn queue(&self) -> Option<&WaitQueue> {
        self.0.queue()
    }
    fn is_ready(&self) -> bool {
        self.0.is_ready()
    }
}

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
        let (reader, writer) = pipe::new();
        let events = Handle::File(OpenFile::from_node(Arc::new(writer), O_WRITE));
        let ports = PORTS.map(|p| p..p + 1).to_vec();
        let service =
            service::Service::start("ps2", "/bin/ps2", String::new(), ports, IRQS.to_vec(), vec![events], 1000)?;
        for irq in IRQS {
            let service = service.clone();
            ctx.on_interrupt(irq, move || service.interrupt(irq));
        }
        ctx.add_device("input", Device::Char(Arc::new(Input(reader))));
        Ok(())
    }
}
