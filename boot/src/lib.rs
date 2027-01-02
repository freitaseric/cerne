//! The contract between the UEFI loader (main.rs), the kernel, and whoever
//! writes a boot partition.
#![no_std]

/// Where things are on the boot partition
pub const LOADER: &str = "EFI/BOOT/BOOTX64.EFI";
pub const KERNEL: &str = "cerne/kernel";
/// The kernel's command line, as text
pub const OPTIONS: &str = "cerne/options.txt";
/// Every file in here becomes a program in /bin.
pub const PROGRAMS: &str = "cerne/bin";

pub const MAX_MODULES: usize = 64;
pub const MAX_REGIONS: usize = 64;

/// First argument of the kernel's entry point; the second is the physical
/// address of a `Handoff`. Change it whenever `Handoff` changes, so that a
/// loader and a kernel that do not fit together are noticed.
pub const MAGIC: u32 = 0xCE24_E001;

/// How the loader enters the kernel, at the entry point that its ELF file
/// names: 64-bit mode, interrupts off, the first 4 GiB mapped one to one, and
/// every segment copied to its physical address. All memory in `ram` is free
/// except for the kernel and the modules. All addresses are below 4 GiB.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Handoff {
    pub command_line: Text,
    pub modules: [Module; MAX_MODULES],
    pub module_count: u64,
    /// Usable RAM as [start, end]
    pub ram: [[u64; 2]; MAX_REGIONS],
    pub ram_count: u64,
    /// The screen, 32 bits per pixel as 0x00RRGGBB. Width 0: there is none.
    pub screen: u64,
    pub width: u32,
    pub height: u32,
    /// Pixels from one line to the next
    pub stride: u32,
    pub _pad: u32,
    /// The ACPI root pointer, or 0
    pub rsdp: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Module {
    pub start: u64,
    pub end: u64,
    pub name: Text,
}
impl Module {
    pub const EMPTY: Self = Self { start: 0, end: 0, name: Text::EMPTY };
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text {
    len: u64,
    bytes: [u8; 128],
}
impl Text {
    pub const EMPTY: Self = Self { len: 0, bytes: [0; 128] };
    /// Add a byte; false if there is no room.
    pub fn push(&mut self, byte: u8) -> bool {
        let Some(slot) = self.bytes.get_mut(self.len as usize) else { return false };
        *slot = byte;
        self.len += 1;
        true
    }
    pub fn as_str(&self) -> &str {
        self.bytes.get(..self.len as usize).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }
}
