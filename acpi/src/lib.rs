//! Finds in the tables of the firmware (ACPI) how to turn the computer off and
//! how to restart it. Nothing else of ACPI is used.
//!
//! The tables are not trusted: whatever they contain, reading them ends, does not
//! panic, and reads only what `memory` gives.
#![no_std]
extern crate alloc;
#[cfg(test)]
mod tests;

use alloc::vec::Vec;

/// Every table starts with this much: signature, length, checksum and so on.
const HEADER: usize = 36;
/// The largest ones, with code, have a few hundred KiB.
const MAX_TABLE: usize = 2 << 20;

/// A register of the chipset
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Register {
    Port(u16),
    /// Its physical address
    Memory(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Power {
    /// The registers of 16 bits that turn the computer off. Most have only one.
    pub control: [Option<Register>; 2],
    /// What each of them calls "off" (SLP_TYP of the state S5), if it was found
    pub off: Option<[u16; 2]>,
    /// The port, and what to write to it, so that the firmware hands over control
    pub enable: Option<(u16, u8)>,
    /// The register of 8 bits that restarts the computer, and what to write
    pub reset: Option<(Register, u8)>,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}
fn is_intact(b: &[u8]) -> bool {
    b.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
}
fn is_root(b: &[u8]) -> bool {
    b.len() >= 20 && b.starts_with(b"RSD PTR ") && is_intact(&b[..20])
}

/// Where the root pointer is in an area of the BIOS that starts at a multiple of 16
pub fn find_root(area: &[u8]) -> Option<usize> {
    (0..area.len()).step_by(16).find(|&at| is_root(&area[at..]))
}

/// Follow the root pointer at `root`. `memory` copies from a physical address, or
/// says that there is nothing.
pub fn read(root: u64, memory: impl Fn(u64, usize) -> Option<Vec<u8>>) -> Result<Power, &'static str> {
    let memory = |at, len| memory(at, len).filter(|b| b.len() == len);
    // None if it has another signature or is damaged
    let table = |at: u64, signature: &[u8; 4]| {
        let header = memory(at, HEADER).filter(|h| h.starts_with(signature))?;
        let len = u32_at(&header, 4)? as usize;
        if !(HEADER..=MAX_TABLE).contains(&len) {
            return None;
        }
        memory(at, len).filter(|t| is_intact(t))
    };

    let pointer = memory(root, 20).filter(|p| is_root(p)).ok_or("the root pointer is damaged")?;
    // Since version 2 there is a second list, with long addresses.
    let extended = memory(root, HEADER).filter(|p| p[15] >= 2 && is_intact(p)).and_then(|p| u64_at(&p, 24));
    let lists = [(extended, b"XSDT", 8), (u32_at(&pointer, 16).map(u64::from), b"RSDT", 4)];
    for (at, signature, size) in lists {
        let Some(list) = at.filter(|&at| at != 0).and_then(|at| table(at, signature)) else { continue };
        let entries = || {
            list[HEADER..].chunks_exact(size).map(|e| e.iter().rev().fold(0, |n, b| n << 8 | *b as u64)).take(256)
        };
        let Some(fixed) = entries().find_map(|at| table(at, b"FACP")) else { continue };
        let mut power = registers(&fixed);
        let code = u64_at(&fixed, 140).filter(|&at| at != 0).or_else(|| u32_at(&fixed, 40).map(u64::from));
        power.off = code
            .and_then(|at| find_off(&table(at, b"DSDT")?))
            .or_else(|| entries().find_map(|at| find_off(&table(at, b"SSDT")?)));
        return Ok(power);
    }
    Err("no intact table describes the chipset")
}

/// What the fixed description table (FADT) says
fn registers(t: &[u8]) -> Power {
    // A longer description that newer versions have
    let long = |at: usize, size: u64| {
        let address = u64_at(t, at + 4)?;
        match t[at] {
            0 if address != 0 && address % size == 0 => Some(Register::Memory(address)),
            1 if address != 0 => Some(Register::Port(address.try_into().ok()?)),
            // shortcut: no registers in the PCI configuration, and none of other
            // kinds; a computer that restarts only that way would need them.
            _ => None,
        }
    };
    let port = |at| u32_at(t, at).and_then(|p| u16::try_from(p).ok()).filter(|&p| p != 0);
    let control = |new, old| long(new, 2).or_else(|| port(old).map(Register::Port));
    let flags = u32_at(t, 112).unwrap_or(0);
    Power {
        // shortcut: not for computers without these registers ("hardware-reduced"),
        // mostly tablets; they have SLEEP_CONTROL_REG instead.
        control: [control(172, 64), control(184, 68)],
        off: None,
        enable: port(48).zip(t.get(52).copied().filter(|&v| v != 0)),
        reset: if flags & 1 << 10 != 0 { long(116, 1).zip(t.get(128).copied()) } else { None },
    }
}

/// Look for `Name (_S5_, Package {a, b, ...})` in compiled code.
///
/// shortcut: this does not run the code. It misses values that are computed, and
/// would also find one inside a condition that does not hold. Nor is the method
/// `_PTS` called, which prepares a few computers. All that needs an interpreter.
fn find_off(code: &[u8]) -> Option<[u16; 2]> {
    (1..code.len()).filter(|&i| code[i..].starts_with(b"_S5_")).find_map(|i| {
        let before = &code[..i];
        if !before.ends_with(&[8]) && !before.ends_with(b"\x08\\") {
            return None;
        }
        let [0x12, package @ ..] = &code[i + 4..] else { return None };
        // The length counts itself. Its first byte says how many others it has.
        let first = *package.first()? as usize;
        let more = first >> 6;
        let high = package.get(1..1 + more)?.iter().rev().fold(0, |n, b| n << 8 | *b as usize);
        let len = if more == 0 { first } else { high << 4 | first & 15 };
        let (&count, mut values) = package.get(1 + more..len)?.split_first()?;
        let a = integer(&mut values)?;
        // Some have both values in one number.
        let both = if count == 1 { [a & 0xFF, a >> 8] } else { [a, integer(&mut values)?] };
        both.iter().all(|&v| v < 8).then_some(both)
    })
}
/// Take a number from the front of compiled code.
fn integer(code: &mut &[u8]) -> Option<u16> {
    let (&kind, rest) = code.split_first()?;
    let size = match kind {
        0 | 1 => 0,
        0x0A => 1,
        0x0B => 2,
        0x0C => 4,
        _ => return None,
    };
    let value = rest.get(..size)?;
    *code = &rest[size..];
    match value {
        [] => Some(kind as u16),
        _ => value.iter().rev().fold(0, |n, b| n << 8 | *b as u32).try_into().ok(),
    }
}
