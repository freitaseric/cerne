//! Finds out what is on a disk, to tell the user before it is erased. Safety does
//! not depend on it: whatever it says, the name of the disk has to be typed.
#![no_std]
extern crate alloc;

use alloc::{format, string::String, vec, vec::Vec};
use esp::gpt::{self, Guid};
use esp::SECTOR;

#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    pub summary: String,
    /// Cerne is installed there, or has files there.
    pub is_cerne: bool,
}

/// How much of a disk's start is looked at, in sectors
const START: u64 = 2048;

const CERNE: &str = "Cerne";
const WINDOWS: &str = "Windows";
const LINUX: &str = "Linux";
const FAT: &str = "FAT";
const OTHER: &str = "other";

const fn guid(a: u32, b: u16, c: u16, d: u64) -> Guid {
    let (a, b, c, d) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes(), d.to_be_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}
/// Types of partitions in a GUID partition table
const KINDS: [(Guid, &str); 7] = [
    (gpt::EFI_SYSTEM, "startup files"),
    (gpt::CERNE, CERNE),
    (guid(0xEBD0A0A2, 0xB9E5, 0x4433, 0x87C0_68B6_B726_99C7), WINDOWS), // or any other data
    (guid(0xE3C9E316, 0x0B5C, 0x4DB8, 0x817D_F92D_F002_15AE), WINDOWS), // reserved by it
    (guid(0x0FC63DAF, 0x8483, 0x4772, 0x8E79_3D69_D847_7DE4), LINUX),
    (guid(0x0657FD6D, 0xA4AB, 0x43C4, 0x84E5_0933_C84B_4F4F), LINUX), // swap
    (guid(0x7C3457EF, 0x0000, 0x11AA, 0xAA11_0030_6543_ECAC), "macOS"),
];

fn partitions(names: Vec<&str>) -> String {
    let mut different: Vec<&str> = Vec::new();
    for name in &names {
        if !different.contains(name) {
            different.push(name);
        }
    }
    match names.len() {
        0 => "A partition table without partitions".into(),
        1 => format!("1 partition: {}", names[0]),
        n => format!("{n} partitions: {}", different.join(", ")),
    }
}

/// `read` gets a sector and a buffer for one or more.
pub fn look<E>(sectors: u64, mut read: impl FnMut(u64, &mut [u8]) -> Result<(), E>) -> Result<Contents, E> {
    let found = |summary: &str| Ok(Contents { summary: summary.into(), is_cerne: false });
    if let Some(parts) = gpt::partitions(sectors, &mut read)? {
        let name = |kind| KINDS.iter().find(|k| k.0 == kind).map_or(OTHER, |k| k.1);
        let is_cerne = parts.iter().any(|p| p.kind == gpt::CERNE);
        return Ok(Contents { summary: partitions(parts.iter().map(|p| name(p.kind)).collect()), is_cerne });
    }
    let mut start = vec![0; START.min(sectors) as usize * SECTOR];
    for (i, part) in start.chunks_mut(64 * SECTOR).enumerate() {
        read(64 * i as u64, part)?;
    }
    let has = |at: usize, what: &[u8]| start.get(at..).is_some_and(|s| s.starts_with(what));
    if has(0, b"CERNEFS") {
        return Ok(Contents { summary: "Files of Cerne".into(), is_cerne: true });
    }
    if has(3, b"NTFS") {
        return found("A Windows file system");
    }
    if has(3, b"EXFAT") || has(54, b"FAT") || has(82, b"FAT") {
        return found("A FAT file system");
    }
    if has(1080, &[0x53, 0xEF]) {
        return found("A Linux file system");
    }
    if has(510, &[0x55, 0xAA]) {
        let kinds: Vec<u8> = (0..4).map(|i| start[446 + 16 * i + 4]).filter(|&k| k != 0).collect();
        if kinds.contains(&0xEE) {
            return found("A damaged partition table");
        }
        let name = |kind: &u8| match kind {
            0x07 | 0x27 => WINDOWS,
            0x01 | 0x04 | 0x06 | 0x0B | 0x0C | 0x0E => FAT,
            0x82 | 0x83 | 0x8E => LINUX,
            _ => OTHER,
        };
        return found(&partitions(kinds.iter().map(name).collect()));
    }
    found(if start.iter().all(|&b| b == 0) { "Looks empty" } else { "Unknown data" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(writes: &[(usize, &[u8])]) -> String {
        let mut disk = vec![0; 3000 * SECTOR];
        for (at, data) in writes {
            disk[*at..at + data.len()].copy_from_slice(data);
        }
        let read = |at: u64, buf: &mut [u8]| {
            buf.copy_from_slice(&disk[at as usize * SECTOR..][..buf.len()]);
            Ok::<_, ()>(())
        };
        let found = look(3000, read).unwrap();
        assert_eq!(found.is_cerne, found.summary.contains("Cerne"));
        found.summary
    }

    #[test]
    fn disks_are_recognized() {
        assert_eq!(summary(&[]), "Looks empty");
        assert_eq!(summary(&[(1_000_000, b"my thesis")]), "Unknown data");
        assert_eq!(summary(&[(0, b"CERNEFS2")]), "Files of Cerne");
        assert_eq!(summary(&[(3, b"NTFS    "), (510, &[0x55, 0xAA])]), "A Windows file system");
        assert_eq!(summary(&[(82, b"FAT32   "), (510, &[0x55, 0xAA])]), "A FAT file system");
        assert_eq!(summary(&[(1080, &[0x53, 0xEF])]), "A Linux file system");
        let mbr: [(usize, &[u8]); 4] = [(450, &[0x83]), (466, &[0x07]), (482, &[0x83]), (510, &[0x55, 0xAA])];
        assert_eq!(summary(&mbr), "3 partitions: Linux, Windows");
        assert_eq!(summary(&[(450, &[0xEE]), (510, &[0x55, 0xAA])]), "A damaged partition table");

        let part = |kind, first| gpt::Partition { kind, id: [1; 16], name: "", first, sectors: 10 };
        let table = |parts: &[gpt::Partition]| {
            let writes = gpt::table(3000, [2; 16], parts).unwrap();
            summary(&writes.each_ref().map(|(at, data)| (*at as usize * SECTOR, &data[..])))
        };
        assert_eq!(table(&[]), "A partition table without partitions");
        assert_eq!(table(&[part([9; 16], 100)]), "1 partition: other");
        let cerne = [part(gpt::EFI_SYSTEM, 100), part(gpt::CERNE, 200)];
        assert_eq!(table(&cerne), "2 partitions: startup files, Cerne");
    }

    #[test]
    fn errors_and_small_disks() {
        assert_eq!(look(3000, |_, _| Err(7)), Err(7));
        assert!(look(0, |_, _| Ok::<_, ()>(())).is_ok());
        assert!(look(1, |_, _| Ok::<_, ()>(())).is_ok());
    }
}
