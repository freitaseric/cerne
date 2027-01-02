//! GUID partition tables.
use crate::{put, SECTOR};
use alloc::{vec, vec::Vec};

/// As on disk: the first three groups are little-endian.
pub type Guid = [u8; 16];

/// C12A7328-F81F-11D2-BA4B-00A0C93EC93B, where the firmware looks for loaders
pub const EFI_SYSTEM: Guid =
    [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B];

/// 860C5FE6-E3A4-458A-8254-3F0911A8A376, our own: the file system of /disk
pub const CERNE: Guid =
    [0xE6, 0x5F, 0x0C, 0x86, 0xA4, 0xE3, 0x8A, 0x45, 0x82, 0x54, 0x3F, 0x09, 0x11, 0xA8, 0xA3, 0x76];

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

/// A partition that was found on a disk
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: Guid,
    pub id: Guid,
    pub first: u64,
    pub sectors: u64,
}

/// Larger tables than this are not read.
const MAX_TABLE: u64 = 64 << 10;

fn number(b: &[u8], at: usize, size: usize) -> u64 {
    b[at..at + size].iter().rev().fold(0, |v, &b| v << 8 | b as u64)
}

/// The partitions on a disk, by the table at its start or, if that is damaged,
/// the copy at its end. None if neither is in order, or the disk is not divided
/// this way. Those returned lie on the disk and do not overlap. `read` gets a
/// sector and a buffer for one or more.
pub fn partitions<E>(
    disk_sectors: u64, mut read: impl FnMut(u64, &mut [u8]) -> Result<(), E>,
) -> Result<Option<Vec<Found>>, E> {
    if disk_sectors < FIRST {
        return Ok(None);
    }
    let mut start = [0; SECTOR];
    read(0, &mut start)?;
    // Without this mark, what is left of a table does not count any more.
    if start[510..] != [0x55, 0xAA] || !(0..4).any(|i| start[446 + 16 * i + 4] == 0xEE) {
        return Ok(None);
    }
    match read_table(1, disk_sectors, &mut read)? {
        None => read_table(disk_sectors - 1, disk_sectors, &mut read),
        found => Ok(found),
    }
}

/// The table whose header is in sector `here`, if everything about it is right
fn read_table<E>(
    here: u64, disk_sectors: u64, read: &mut impl FnMut(u64, &mut [u8]) -> Result<(), E>,
) -> Result<Option<Vec<Found>>, E> {
    let mut h = [0; SECTOR];
    read(here, &mut h)?;
    let (size, sum) = (number(&h, 12, 4) as usize, number(&h, 16, 4));
    if &h[..8] != b"EFI PART" || !(92..=SECTOR).contains(&size) {
        return Ok(None);
    }
    h[16..20].fill(0);
    let [this, first, last, table] = [24, 40, 48, 72].map(|at| number(&h, at, 8));
    let [count, entry, entries_sum] = [80, 84, 88].map(|at| number(&h, at, 4));
    let bytes = count * entry;
    let behind = table.saturating_add(bytes.div_ceil(SECTOR as u64));
    let sane = crc32(&h[..size]) as u64 == sum
        && this == here
        && entry >= ENTRY as u64
        && (1..=MAX_TABLE).contains(&bytes)
        && first <= last
        && last < disk_sectors
        && behind <= disk_sectors
        && (behind <= first || table > last);
    if !sane {
        return Ok(None);
    }
    let mut entries = vec![0; (bytes as usize).next_multiple_of(SECTOR)];
    read(table, &mut entries)?;
    entries.truncate(bytes as usize);
    if crc32(&entries) as u64 != entries_sum {
        return Ok(None);
    }
    let mut found: Vec<Found> = Vec::new();
    for e in entries.chunks_exact(entry as usize).filter(|e| e[..16] != [0; 16]) {
        let (start, end) = (number(e, 32, 8), number(e, 40, 8));
        let overlaps = |o: &Found| o.first <= end && start < o.first + o.sectors;
        if start < first || end > last || start > end || found.iter().any(overlaps) {
            return Ok(None);
        }
        let [kind, id] = [0, 16].map(|at| e[at..at + 16].try_into().unwrap());
        found.push(Found { kind, id, first: start, sectors: end - start + 1 });
    }
    Ok(Some(found))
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
        super::number(b, at, 8)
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

    const LAST: usize = 9_999;
    fn disk(parts: &[Partition]) -> Vec<u8> {
        let mut disk = vec![0; (LAST + 1) * SECTOR];
        for (at, data) in table(LAST as u64 + 1, [7; 16], parts).unwrap() {
            put(&mut disk, at as usize * SECTOR, &data);
        }
        disk
    }
    /// Panics if more than the disk is asked for
    fn find(disk: &[u8]) -> Option<Vec<Found>> {
        let read = |at: u64, buf: &mut [u8]| {
            buf.copy_from_slice(&disk[at as usize * SECTOR..][..buf.len()]);
            Ok::<_, ()>(())
        };
        partitions((disk.len() / SECTOR) as u64, read).unwrap()
    }

    #[test]
    fn a_table_is_found_even_if_one_copy_is_damaged() {
        let parts = [part(2048, 4000), part(6048, 100)];
        let good = disk(&parts);
        let found = find(&good).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], Found { kind: EFI_SYSTEM, id: parts[1].id, first: 6048, sectors: 100 });
        for place in [0, 20, 60, SECTOR + 40] {
            let mut d = good.clone();
            d[SECTOR + place] ^= 1; // the header at the start, then its entries
            assert_eq!(find(&d).as_ref(), Some(&found));
            d[LAST * SECTOR] ^= 1;
            assert_eq!(find(&d), None);
        }
        let mut d = good.clone();
        d[510] = 0; // somebody has put something else there
        assert_eq!(find(&d), None);
        assert_eq!(find(&[0; 100 * SECTOR]), None);
        assert_eq!(find(&[0; SECTOR]), None);
        assert_eq!(find(&disk(&[])), Some(vec![]));
    }

    #[test]
    fn hostile_tables_are_refused() {
        /// Change a header or its entries, with checksums that fit.
        fn forge(disk: &mut [u8], header: usize, change: impl Fn(&mut [u8], &mut [u8])) {
            let mut h = disk[header * SECTOR..][..SECTOR].to_vec();
            let mut e = disk[number(&h, 72) as usize * SECTOR..][..TABLE * SECTOR].to_vec();
            change(&mut h, &mut e);
            put(&mut h, 88, &crc32(&e).to_le_bytes());
            put(&mut h, 16, &[0; 4]);
            let sum = crc32(&h[..92]).to_le_bytes();
            put(&mut h, 16, &sum);
            put(disk, header * SECTOR, &h);
            let table = number(&h, 72).min(LAST as u64) as usize;
            if table + TABLE <= LAST {
                put(disk, table * SECTOR, &e);
            }
        }
        type Change = fn(&mut [u8], &mut [u8]);
        let changes: [Change; 14] = [
            |_, _| {},
            |h, _| put(h, 12, &600u32.to_le_bytes()), // size of the header
            |h, _| put(h, 24, &5u64.to_le_bytes()), // where it is
            |h, _| put(h, 40, &9_000_000u64.to_le_bytes()), // first usable sector
            |h, _| put(h, 48, &10_000u64.to_le_bytes()), // last one
            |h, _| put(h, 72, &9_990u64.to_le_bytes()), // where the entries are
            |h, _| put(h, 72, &u64::MAX.to_le_bytes()),
            |h, _| put(h, 72, &3000u64.to_le_bytes()), // inside a partition
            |h, _| put(h, 80, &u32::MAX.to_le_bytes()), // how many
            |h, _| put(h, 84, &0u32.to_le_bytes()), // how large
            |_, e| put(e, 32, &1u64.to_le_bytes()), // first sector of a partition
            |_, e| put(e, 40, &9_999u64.to_le_bytes()), // last one
            |_, e| put(e, 40, &100u64.to_le_bytes()),
            |_, e| put(e, 40, &6_048u64.to_le_bytes()), // the first of the next
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut d = disk(&[part(2048, 4000), part(6048, 100)]);
            forge(&mut d, 1, change);
            forge(&mut d, LAST, change);
            assert_eq!(find(&d).is_some(), i == 0, "change {i}");
        }
    }
}
