//! What the boot loader tells us. Copied out before any memory is allocated,
//! because the loader's structures lie in memory we are about to hand out.
use crate::display::Framebuffer;
use crate::mm::{phys_to_ptr, MAX_PHYS};
use abi::DisplayInfo;

pub const MAX_MODULES: usize = 64;
const MAX_REGIONS: usize = 32;

#[derive(Clone, Copy)]
pub struct Text {
    len: usize,
    bytes: [u8; 128],
}
impl Text {
    const EMPTY: Self = Self { len: 0, bytes: [0; 128] };
    /// A NUL-terminated string, cut to what fits.
    unsafe fn read(phys: u64) -> Self {
        let mut t = Self::EMPTY;
        while t.len < t.bytes.len() {
            let b = *phys_to_ptr::<u8>(phys + t.len as u64);
            if b == 0 {
                break;
            }
            t.bytes[t.len] = b;
            t.len += 1;
        }
        t
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

pub struct BootInfo {
    pub command_line: Text,
    /// (start, end, name)
    pub modules: [(u64, u64, Text); MAX_MODULES],
    pub module_count: usize,
    /// Usable RAM as (start, end)
    pub ram: [(u64, u64); MAX_REGIONS],
    pub ram_count: usize,
    pub screen: Option<Framebuffer>,
}

pub unsafe fn parse(info: u64) -> BootInfo {
    let word = |at: u64| *phys_to_ptr::<u32>(info + at) as u64;
    let mut b = BootInfo {
        command_line: Text::EMPTY,
        modules: [(0, 0, Text::EMPTY); MAX_MODULES],
        module_count: 0,
        ram: [(0, 0); MAX_REGIONS],
        ram_count: 0,
        screen: None,
    };
    let flags = word(0);
    if flags & (1 << 2) != 0 {
        b.command_line = Text::read(word(16));
    }
    if flags & (1 << 3) != 0 {
        b.module_count = (word(20) as usize).min(MAX_MODULES);
        for (i, m) in b.modules[..b.module_count].iter_mut().enumerate() {
            let e = phys_to_ptr::<u32>(word(24) + i as u64 * 16);
            let name = match *e.add(2) {
                0 => Text::EMPTY,
                p => Text::read(p as u64),
            };
            *m = (*e as u64, *e.add(1) as u64, name);
        }
    }
    if flags & (1 << 12) != 0 {
        let byte = |at: u64| *phys_to_ptr::<u8>(info + at);
        // Red, green and blue have to be at bits 16, 8 and 0. The specification
        // puts this description at offset 110, but GRUB at 112.
        let usual = |at: u64| (byte(at), byte(at + 2), byte(at + 4)) == (16, 8, 0);
        let direct_color = byte(109) == 1 && byte(108) == 32;
        if direct_color && (usual(110) || usual(112)) {
            let pitch = word(96) as u32;
            let size = DisplayInfo { width: word(100) as u32, height: word(104) as u32, stride: pitch / 4, _pad: 0 };
            b.screen = Some(Framebuffer { phys: word(88) | word(92) << 32, info: size });
        }
    }
    assert!(flags & (1 << 6) != 0, "the boot loader gave no memory map");
    let (mut at, end) = (word(48), word(48) + word(44));
    while at < end && b.ram_count < MAX_REGIONS {
        let e = phys_to_ptr::<u32>(at);
        let start = phys_to_ptr::<u64>(at + 4).read_unaligned();
        let len = phys_to_ptr::<u64>(at + 12).read_unaligned();
        if *e.add(5) == 1 && start < MAX_PHYS {
            b.ram[b.ram_count] = (start, start.saturating_add(len).min(MAX_PHYS));
            b.ram_count += 1;
        }
        at += *e as u64 + 4;
    }
    b
}
