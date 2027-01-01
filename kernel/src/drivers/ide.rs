//! The kernel's part of the IDE driver: recognize the controller and grant its
//! ports and interrupt lines to the process that does the work, user/src/bin/ide.rs.
use super::{service, Device, DeviceId, DeviceInfo, Driver, Probe};
use crate::log;
use abi::Errno;
use alloc::{format, string::String, vec::Vec};

pub struct IdeDriver;
impl Driver for IdeDriver {
    fn name(&self) -> &'static str {
        "ide"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        matches!(info.id, DeviceId::Pci { class: 1, subclass: 1, .. })
    }
    fn probe(&self, info: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        let DeviceId::Pci { interface, .. } = info.id else { return Err(Errno::Invalid) };
        let (mut args, mut ports, mut irqs) = (String::new(), Vec::new(), Vec::new());
        for (n, legacy) in [(0x1F0, 0x3F6, 14), (0x170, 0x376, 15)].into_iter().enumerate() {
            // A channel sits at the traditional ports unless its bit says it is
            // in native mode; then the BARs have the addresses.
            let (io, control, irq) = match interface & (1 << (2 * n)) {
                0 => legacy,
                _ => (info.bars[2 * n], info.bars[2 * n + 1].saturating_add(2), info.irq),
            };
            if io == 0 {
                continue;
            }
            for range in [io..io + 8, control..control + 1] {
                ctx.claim_ports(range.clone())?;
                ports.push(range);
            }
            if (1..16).contains(&irq) && !irqs.contains(&irq) {
                irqs.push(irq);
            }
            args += &format!("{n},{io},{control} ");
        }
        // In test mode the driver misbehaves on request.
        let timeout = if super::test_mode() {
            args += "test";
            1_500
        } else {
            15_000 // a sleeping disk needs several seconds to spin up
        };
        let service = service::Service::start("ide", "/bin/ide", args, ports, irqs.clone(), Vec::new(), timeout)?;
        for irq in irqs {
            let service = service.clone();
            ctx.on_interrupt(irq, move || service.interrupt(irq));
        }
        let disks = service::disks(&service).inspect_err(|_| service.stop())?;
        for (unit, disk) in disks {
            let name = if disk.is_removable() {
                // The first one is plain "cdrom", which programs look for.
                let others = ctx.devices.iter().filter(|d| d.0.starts_with("cdrom")).count();
                if others == 0 { "cdrom".into() } else { format!("cdrom{others}") }
            } else {
                log!("disk{unit}: {} MiB", (disk.sectors() * super::SECTOR as u64) >> 20);
                format!("disk{unit}")
            };
            ctx.add_device(&name, Device::Block(disk));
        }
        Ok(())
    }
}
