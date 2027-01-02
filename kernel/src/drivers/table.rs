//! Drivers of PCI devices that are processes: one line for each. Nothing else in
//! the kernel has to know about them. docs/drivers.md tells how to write one.
use super::{input, pci, service, DeviceId, DeviceInfo, Driver, Probe};
use crate::file::Handle;
use crate::fs;
use crate::mm::{shared::SharedMemory, PAGE};
use abi::Errno;
use alloc::{format, sync::Arc, vec::Vec};

pub enum Kind {
    /// Answers `abi::block`. Its disks become /dev/disk0 and so on.
    Block,
    /// Writes `InputEvent`s to DRIVER_EVENTS_FD, for /dev/input.
    Input,
    /// Programs send it requests, as "dev:net0" for `Server("net")`.
    Server(&'static str),
}

pub struct PciDriver {
    /// The program is /bin/<name>. If there is none, the device is not used.
    pub name: &'static str,
    /// PCI class, subclass and interface, such as 0x01_08_02
    pub class: u32,
    /// (vendor, device) of the supported models; if empty, all of the class
    pub models: &'static [(u16, u16)],
    pub kind: Kind,
}

/// Intel's cards that system/ethernet knows how to set up
const ETHERNET: &[(u16, u16)] = &[
    (0x8086, 0x10D3), // 82574L, QEMU's "e1000e"
    // The same chip in two other forms. Only from the documentation, not tested:
    (0x8086, 0x10F6), // 82574LA
    (0x8086, 0x150C), // 82583V
    // Old ones that virtual machines imitate. The real ones are not tested.
    (0x8086, 0x100E), // 82540EM, QEMU's "e1000"
    (0x8086, 0x100F), // 82545EM
];

pub static DRIVERS: [PciDriver; 5] = [
    PciDriver { name: "nvme", class: 0x01_08_02, models: &[], kind: Kind::Block },
    PciDriver { name: "ahci", class: 0x01_06_01, models: &[], kind: Kind::Block },
    PciDriver { name: "usb", class: 0x0C_03_30, models: &[], kind: Kind::Input },
    PciDriver { name: "ethernet", class: 0x02_00_00, models: ETHERNET, kind: Kind::Server("net") },
    PciDriver { name: "audio", class: 0x04_03_00, models: &[], kind: Kind::Server("audio") },
];
/// QEMU's device for teaching. Only in test mode, for tests/features/drivers.py.
pub static EDU: PciDriver =
    PciDriver { name: "edu", class: 0x00_FF_00, models: &[(0x1234, 0x11E8)], kind: Kind::Server("edu") };

impl Driver for PciDriver {
    fn name(&self) -> &'static str {
        self.name
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        let DeviceId::Pci { vendor, device, class, subclass, interface, .. } = info.id else { return false };
        self.class == u32::from_be_bytes([0, class, subclass, interface])
            && (self.models.is_empty() || self.models.contains(&(vendor, device)))
            && fs::resolve(&format!("/bin/{}", self.name)).is_ok()
    }
    fn probe(&self, info: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        let DeviceId::Pci { address, vendor, device, .. } = info.id else { return Err(Errno::Invalid) };
        let (function, bars) = pci::Function::new(address, service::free_message()?, info.irq)?;
        let mut handles = Vec::new();
        if matches!(self.kind, Kind::Input) {
            handles.push(input::events()?);
        }
        let mut args = format!("pci={vendor:04x}:{device:04x}");
        for (n, at, size) in bars {
            let fd = abi::DRIVER_FD + 1 + handles.len() as u64;
            args += &format!(" bar{n}={fd},{},{size}", at % PAGE);
            handles.push(Handle::Memory(SharedMemory::device(at, size)));
        }
        if super::test_mode() {
            args += " test";
        }
        let public = match self.kind {
            Kind::Server(prefix) => Some(service::free_name(prefix)),
            _ => None,
        };
        let irqs = [function.irq].into();
        let grants = service::Grants { args, irqs, handles, public, device: Some(Arc::new(function)), ..Default::default() };
        let service = service::Service::start(self.name, &format!("/bin/{}", self.name), grants, super::disk_timeout_ms())?;
        match self.kind {
            Kind::Block => ctx.add_disks(&service),
            _ => Ok(()),
        }
    }
}
