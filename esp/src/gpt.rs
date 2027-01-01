//! GUID partition tables.
use crate::{put, SECTOR};
use alloc::{vec, vec::Vec};

/// As on disk: the first three groups are little-endian.
pub type Guid = [u8; 16];

/// C12A7328-F81F-11D2-BA4B-00A0C93EC93B, where the firmware looks for loaders
pub const EFI_SYSTEM: Guid =
    [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B];

const ENTRIES: usize = 128;
const ENTRY: usize = 128;
const TABLE: usize = ENTRIES * ENTRY / SECTOR;
/// The first sector a partition may use, and what has to stay free at the end.
pub const FIRST: u64 = 2 + TABLE as u64;
pub const RESERVED_AT_END: u64 = 1 + TABLE as u64;

pub struct Partition<'a> {
    pub kind: Guid,
    pub id: Guid,
    /// 36 UTF-16 units at most
    pub name: &'a str,
    pub first: u64,
    pub sectors: u64,
}

/// Mark 16 random bytes as a random GUID.
pub fn random_id(mut random: [u8; 16]) -> Guid {
    random[7] = random[7] & 0x0F | 0x40;
    random[8] = random[8] & 0x3F | 0x80;
    random
}

/// What to write to a disk of this size, as (first sector, data), in this
/// order: the copy at the end, then the table at the start.
pub fn table(disk_sectors: u64, id: Guid, partitions: &[Partition]) -> Result<[(u64, Vec<u8>); 2], &'static str> {
    let end = disk_sectors.checked_sub(RESERVED_AT_END).ok_or("the disk is too small")?;
    let mut entries = vec![0; TABLE * SECTOR];
    if partitions.len() > ENTRIES {
        return Err("too many partitions");
    }
    for (i, p) in partitions.iter().enumerate() {
        let behind = p.first.checked_add(p.sectors).ok_or("a partition does not fit on the disk")?;
        if p.first < FIRST || p.sectors == 0 || behind > end {
            return Err("a partition does not fit on the disk");
        }
        if partitions[..i].iter().any(|o| o.first < behind && p.first < o.first + o.sectors) {
            return Err("partitions overlap");
        }
        if p.name.encode_utf16().count() > 36 {
            return Err("the name of a partition is too long");
        }
        let e = &mut entries[i * ENTRY..][..ENTRY];
        put(e, 0, &p.kind);
        put(e, 16, &p.id);
        put(e, 32, &p.first.to_le_bytes());
        put(e, 40, &(behind - 1).to_le_bytes());
        for (i, c) in p.name.encode_utf16().enumerate() {
            put(e, 56 + 2 * i, &c.to_le_bytes());
        }
    }
    let header = |here: u64, other: u64, table: u64| {
        let mut h = vec![0; SECTOR];
        put(&mut h, 0, b"EFI PART\0\0\x01\0\x5C\0\0\0"); // version 1.0, 92 bytes
        for (at, v) in [(24, here), (32, other), (40, FIRST), (48, end - 1), (72, table)] {
            put(&mut h, at, &v.to_le_bytes());
        }
        put(&mut h, 56, &id);
        put(&mut h, 80, &(ENTRIES as u32).to_le_bytes());
        put(&mut h, 84, &(ENTRY as u32).to_le_bytes());
        put(&mut h, 88, &crc32(&entries).to_le_bytes());
        let sum = crc32(&h[..92]);
        put(&mut h, 16, &sum.to_le_bytes());
        h
    };
    let last = disk_sectors - 1;

    // For old programs: one partition of unknown type over the whole disk
    let mut start = vec![0; SECTOR];
    put(&mut start, 446, &[0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0]);
    put(&mut start, 458, &(last.min(u32::MAX as u64) as u32).to_le_bytes());
    put(&mut start, 510, &[0x55, 0xAA]);
    start.extend(header(1, last, 2));
    start.extend(&entries);

    let mut copy = entries.clone();
    copy.extend(header(last, 1, end));
    Ok([(end, copy), (0, start)])
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |sum, &b| {
        (0..8).fold(sum ^ b as u32, |s, _| if s & 1 != 0 { s >> 1 ^ 0xEDB8_8320 } else { s >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(b: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
    }
    fn part(first: u64, sectors: u64) -> Partition<'static> {
        Partition { kind: EFI_SYSTEM, id: random_id([9; 16]), name: "Ação", first, sectors }
    }

    #[test]
    fn both_copies_describe_the_disk() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let [(at, copy), (0, start)] = table(10_000, [7; 16], &[part(2048, 4000)]).unwrap() else { panic!() };
        assert_eq!(at as usize + copy.len() / SECTOR, 10_000);
        assert_eq!(start[510..512], [0x55, 0xAA]);
        let (main, other) = (&start[SECTOR..][..SECTOR], &copy[TABLE * SECTOR..]);
        for (h, here, there, table) in [(main, 1, 9999, 2), (other, 9999, 1, at)] {
            assert_eq!((number(h, 24), number(h, 32), number(h, 72)), (here, there, table));
            assert_eq!((number(h, 40), number(h, 48)), (34, at - 1));
            let mut h = h[..92].to_vec();
            let sum: Vec<u8> = h.splice(16..20, [0; 4]).collect();
            assert_eq!(crc32(&h).to_le_bytes(), sum[..]);
        }
        let entries = &start[2 * SECTOR..];
        assert_eq!(entries, &copy[..TABLE * SECTOR]);
        assert_eq!((number(entries, 32), number(entries, 40)), (2048, 6047));
        assert_eq!(entries[56..64], [b'A', 0, 0xE7, 0, 0xE3, 0, b'o', 0]);
    }

    #[test]
    fn impossible_tables_are_refused() {
        let bad = |sectors, parts: &[Partition]| table(sectors, [7; 16], parts).is_err();
        assert!(bad(20, &[]));
        assert!(bad(10_000, &[part(33, 10)]));
        assert!(bad(10_000, &[part(2048, 0)]));
        assert!(bad(10_000, &[part(9000, 968)]));
        assert!(!bad(10_000, &[part(9000, 967)]));
        assert!(bad(10_000, &[part(u64::MAX, 2)]));
        assert!(bad(10_000, &[part(2048, 100), part(2147, 1)]));
        assert!(!bad(10_000, &[part(2048, 100), part(2148, 1)]));
    }
}
