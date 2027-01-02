//! What the boot loader tells us. Copied out before any memory is allocated,
//! because the loader's structures lie in memory we are about to hand out.
use crate::display::Framebuffer;
use crate::mm::{phys_to_ptr, MAX_PHYS};
use abi::DisplayInfo;
use boot::{Handoff, Module, Text, MAX_MODULES, MAX_REGIONS};

/// A NUL-terminated string, cut to what fits.
unsafe fn read_text(phys: u64) -> Text {
    let (mut t, mut at) = (Text::EMPTY, phys);
    loop {
        let b = *phys_to_ptr::<u8>(at);
        if b == 0 || !t.push(b) {
            return t;
        }
        at += 1;
    }
}

pub struct BootInfo {
    pub command_line: Text,
    pub modules: [Module; MAX_MODULES],
    pub module_count: usize,
    /// Usable RAM as [start, end]
    pub ram: [[u64; 2]; MAX_REGIONS],
    pub ram_count: usize,
    pub screen: Option<Framebuffer>,
    /// Physical address of the ACPI root pointer. Multiboot does not tell;
    /// `acpi` searches for it then.
    pub rsdp: Option<u64>,
    pub by_uefi: bool,
    /// What our own loader tells; see `Handoff`.
    pub partition: [u8; 16],
    pub kernel_file: [u64; 2],
    pub loader_file: [u64; 2],
}

/// From our own UEFI loader
pub unsafe fn from_loader(info: u64) -> BootInfo {
    let h = &*phys_to_ptr::<Handoff>(info);
    let size = DisplayInfo { width: h.width, height: h.height, stride: h.stride, _pad: 0 };
    BootInfo {
        command_line: h.command_line,
        modules: h.modules,
        module_count: h.module_count as usize,
        ram: h.ram,
        ram_count: h.ram_count as usize,
        screen: (h.width != 0).then_some(Framebuffer { phys: h.screen, info: size }),
        rsdp: (h.rsdp != 0).then_some(h.rsdp),
        by_uefi: true,
        partition: h.partition,
        kernel_file: h.kernel_file,
        loader_file: h.loader_file,
    }
}

pub unsafe fn parse(info: u64) -> BootInfo {
    let word = |at: u64| *phys_to_ptr::<u32>(info + at) as u64;
    let mut b = BootInfo {
        command_line: Text::EMPTY,
        modules: [Module::EMPTY; MAX_MODULES],
        module_count: 0,
        ram: [[0; 2]; MAX_REGIONS],
        ram_count: 0,
        screen: None,
        rsdp: None,
        by_uefi: false,
        partition: [0; 16],
        kernel_file: [0; 2],
        loader_file: [0; 2],
    };
    let flags = word(0);
    if flags & (1 << 2) != 0 {
        b.command_line = read_text(word(16));
    }
    if flags & (1 << 3) != 0 {
        b.module_count = (word(20) as usize).min(MAX_MODULES);
        for (i, m) in b.modules[..b.module_count].iter_mut().enumerate() {
            let e = phys_to_ptr::<u32>(word(24) + i as u64 * 16);
            let name = match *e.add(2) {
                0 => Text::EMPTY,
                p => read_text(p as u64),
            };
            *m = Module { start: *e as u64, end: *e.add(1) as u64, name };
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
            b.ram[b.ram_count] = [start, start.saturating_add(len).min(MAX_PHYS)];
            b.ram_count += 1;
        }
        at += *e as u64 + 4;
    }
    b
}
