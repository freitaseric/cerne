//! Turning the computer off and restarting it, at the level of the hardware.
//! `acpi/` reads the tables; `power` decides when.
use crate::arch::{inb, inw, outb, outw, reset_by_fault};
use crate::mm::{page_down, paging, phys_to_ptr, MAX_PHYS};
use crate::sched::{sleep_ms, uptime_ms};
use crate::{log, sync::SpinLock};
use ::acpi::{find_root, Power, Register};
use alloc::vec::Vec;

static FOUND: SpinLock<Option<Power>> = SpinLock::new(None);

/// Copy from the tables.
/// shortcut: only below MAX_PHYS. Once the kernel sees more memory, raising that
/// is enough; firmware usually puts them below 4 GiB anyway.
fn copy(at: u64, len: usize) -> Option<Vec<u8>> {
    at.checked_add(len as u64).filter(|&end| end <= MAX_PHYS)?;
    let mut out = Vec::new();
    out.try_reserve_exact(len).ok()?;
    out.extend_from_slice(unsafe { core::slice::from_raw_parts(phys_to_ptr(at), len) });
    Some(out)
}

/// The root pointer of a PC with a BIOS: in the first KiB of the BIOS's own data,
/// or in its ROM
fn search() -> Option<u64> {
    let data = u16::from_le_bytes(copy(0x40E, 2)?.try_into().ok()?) as u64 * 16;
    let areas = [(data, 1 << 10), (0xE_0000, 128 << 10)];
    areas.into_iter().filter(|a| a.0 >= 0x8_0000).find_map(|(at, len)| Some(at + find_root(&copy(at, len)?)? as u64))
}

/// Read the tables. `root` is what the boot loader says.
pub fn init(root: Option<u64>) {
    let Some(root) = root.or_else(search) else { return log!("ACPI: not found") };
    log!("ACPI: root pointer at {root:#x}");
    match ::acpi::read(root, copy) {
        Ok(power) => {
            if power.off.is_none() || power.control[0].is_none() {
                log!("ACPI: no way to turn the computer off");
            }
            *FOUND.lock() = Some(power);
        }
        Err(e) => log!("ACPI: {e}"),
    }
}

/// Where a register in memory is for the kernel. Each call uses up a page of
/// addresses, which does not matter at the end.
fn map(at: u64) -> Option<u64> {
    Some(paging::map_device(page_down(at)).ok()? + (at - page_down(at)))
}
fn read(r: Register) -> u16 {
    match r {
        Register::Port(p) => unsafe { inw(p) },
        Register::Memory(at) => map(at).map_or(0, |va| unsafe { (va as *const u16).read_volatile() }),
    }
}
fn write(r: Register, v: u16) {
    match r {
        Register::Port(p) => unsafe { outw(p, v) },
        Register::Memory(at) => drop(map(at).map(|va| unsafe { (va as *mut u16).write_volatile(v) })),
    }
}

/// Returns only if the computer is still on.
pub fn turn_off() {
    /// Bits of the control register: the chipset listens to us and not to the
    /// firmware; what "off" is; do it
    const ENABLED: u16 = 1;
    const TYPE: u16 = 7 << 10;
    const SLEEP: u16 = 1 << 13;
    let Some(Power { control: [Some(first), second], off: Some(off), enable, .. }) = *FOUND.lock() else { return };
    // Not earlier: until then, the firmware reacts to the power button.
    if let Some((port, v)) = enable.filter(|_| read(first) & ENABLED == 0) {
        unsafe { outb(port, v) };
        let start = uptime_ms();
        while read(first) & ENABLED == 0 && uptime_ms() - start < 3000 {
            sleep_ms(1);
        }
    }
    let registers = || [Some(first), second].into_iter().zip(off).filter_map(|(r, v)| Some((r?, v << 10)));
    for last in [0, SLEEP] {
        for (r, v) in registers() {
            write(r, read(r) & !(TYPE | SLEEP) | v | last);
        }
    }
    sleep_ms(3000);
}

/// Try one way after the other.
pub fn restart() -> ! {
    const WAIT_MS: u64 = 500;
    let found = *FOUND.lock();
    if let Some((register, v)) = found.and_then(|f| f.reset) {
        match register {
            Register::Port(p) => unsafe { outb(p, v) },
            Register::Memory(at) => drop(map(at).map(|va| unsafe { (va as *mut u8).write_volatile(v) })),
        }
        sleep_ms(WAIT_MS);
    }
    // The keyboard controller, once it takes commands
    let start = uptime_ms();
    while unsafe { inb(0x64) } & 2 != 0 && uptime_ms() - start < WAIT_MS {
        sleep_ms(1);
    }
    unsafe { outb(0x64, 0xFE) };
    sleep_ms(WAIT_MS);
    // The chipset: choose a hard reset, then do it
    unsafe { outb(0xCF9, 2) };
    sleep_ms(1);
    unsafe { outb(0xCF9, 6) };
    sleep_ms(WAIT_MS);
    reset_by_fault()
}
