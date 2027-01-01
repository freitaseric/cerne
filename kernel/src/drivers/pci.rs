//! PCI bus: finds devices through configuration ports 0xCF8/0xCFC.
use super::{DeviceId, DeviceInfo};
use crate::arch::{inl, outl};
use crate::sync::SpinLock;
use alloc::format;

/// The two ports are used as a pair.
static CONFIG: SpinLock<()> = SpinLock::new(());

fn read(bus: u32, slot: u32, function: u32, reg: u32) -> u32 {
    let _pair = CONFIG.lock();
    unsafe {
        outl(0xCF8, 1 << 31 | bus << 16 | slot << 11 | function << 8 | reg);
        inl(0xCFC)
    }
}

pub fn scan(mut found: impl FnMut(DeviceInfo)) {
    for bus in 0..256 {
        for slot in 0..32 {
            let mut functions = 1;
            let mut f = 0;
            while f < functions {
                let id = read(bus, slot, f, 0);
                if id & 0xFFFF != 0xFFFF {
                    let header = read(bus, slot, f, 0x0C) >> 16;
                    if f == 0 && header & 0x80 != 0 {
                        functions = 8;
                    }
                    let class = read(bus, slot, f, 0x08);
                    let mut bars = [0; 6];
                    if header & 0x7F == 0 {
                        for (i, bar) in bars.iter_mut().enumerate() {
                            let v = read(bus, slot, f, 0x10 + 4 * i as u32);
                            if v & 1 != 0 {
                                *bar = (v & 0xFFFC) as u16;
                            }
                        }
                    }
                    found(DeviceInfo {
                        id: DeviceId::Pci {
                            vendor: id as u16,
                            device: (id >> 16) as u16,
                            class: (class >> 24) as u8,
                            subclass: (class >> 16) as u8,
                            interface: (class >> 8) as u8,
                        },
                        location: format!("pci {bus:02x}:{slot:02x}.{f}"),
                        bars,
                        irq: read(bus, slot, f, 0x3C) as u8,
                    });
                }
                f += 1;
            }
        }
    }
}
