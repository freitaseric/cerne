//! The "Bochs" graphics adapter of QEMU, Bochs and VirtualBox. On other
//! machines the boot loader has to set up the screen, as GRUB does.
use super::{DeviceId, DeviceInfo, Driver, Probe};
use crate::arch::{inw, outw};
use crate::display::{self, Framebuffer};
use abi::{DisplayInfo, Errno};

const INDEX: u16 = 0x1CE;
const DATA: u16 = 0x1CF;
const WIDTH: u16 = 1024;
const HEIGHT: u16 = 768;

fn read(reg: u16) -> u16 {
    unsafe {
        outw(INDEX, reg);
        inw(DATA)
    }
}
fn write(reg: u16, v: u16) {
    unsafe {
        outw(INDEX, reg);
        outw(DATA, v);
    }
}

pub struct BochsDriver;
impl Driver for BochsDriver {
    fn name(&self) -> &'static str {
        "bochs-display"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        let known = matches!(
            info.id,
            DeviceId::Pci { vendor: 0x1234, device: 0x1111, .. } | DeviceId::Pci { vendor: 0x80EE, device: 0xBEEF, .. }
        );
        known && !display::available() // the boot loader may have been faster
    }
    fn probe(&self, info: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        ctx.claim_ports(INDEX..DATA + 1)?;
        let phys = info.memory[0];
        if phys == 0 || read(0) & 0xFFF0 != 0xB0C0 {
            return Err(Errno::NotFound);
        }
        write(4, 0); // off while changing the mode
        write(1, WIDTH);
        write(2, HEIGHT);
        write(3, 32);
        write(4, 0x41); // on, with a linear framebuffer
        if (read(1), read(2), read(3)) != (WIDTH, HEIGHT, 32) {
            return Err(Errno::Io);
        }
        let info = DisplayInfo { width: WIDTH as u32, height: HEIGHT as u32, stride: read(6) as u32, _pad: 0 };
        display::attach(Framebuffer { phys, info })
    }
}
