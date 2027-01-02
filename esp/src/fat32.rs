//! A new FAT32 file system with given files. Every file is in one piece.
use crate::{put, SECTOR};
use alloc::{format, string::String, string::ToString, vec, vec::Vec};

const RESERVED: u64 = 32;
/// With fewer clusters than this, it would be FAT16.
const MIN_CLUSTERS: u64 = 65_525;
const LAST: u32 = 0x0FFF_FFFF;
const DIRECTORY: u8 = 0x10;
const FILE: u8 = 0x20;
const LONG_NAME: u8 = 0x0F;
/// 1980-01-01; zero would not be a date.
const DATE: [u8; 2] = [0x21, 0];

pub struct Volume<'a> {
    sectors: u64,
    /// Sectors per cluster
    cluster: u64,
    /// Sectors per copy of the allocation table
    fat: u64,
    /// Directories, the root first, then files
    nodes: Vec<Node<'a>>,
}

struct Node<'a> {
    path: String,
    /// `None` for a directory
    data: Option<&'a [u8]>,
    first: u32,
    clusters: u32,
}

/// (directory, name)
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// A name that fits the original format, eight upper-case letters and three more
fn short_name(name: &str) -> Option<[u8; 11]> {
    let (stem, extension) = name.split_once('.').unwrap_or((name, ""));
    let fits = |s: &str, n| s.len() <= n && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    (!stem.is_empty() && fits(stem, 8) && fits(extension, 3)).then(|| {
        let mut short = [b' '; 11];
        put(&mut short, 0, stem.as_bytes());
        put(&mut short, 8, extension.as_bytes());
        short
    })
}

fn entry(name: &[u8; 11], attributes: u8, first: u32, size: u32) -> [u8; 32] {
    let mut e = [0; 32];
    put(&mut e, 0, name);
    e[11] = attributes;
    for at in [16, 18, 24] {
        put(&mut e, at, &DATE);
    }
    put(&mut e, 20, &((first >> 16) as u16).to_le_bytes());
    put(&mut e, 26, &(first as u16).to_le_bytes());
    put(&mut e, 28, &size.to_le_bytes());
    e
}

impl<'a> Volume<'a> {
    /// Plan a file system. `files` are paths such as "EFI/BOOT/BOOTX64.EFI" and
    /// contents; directories are created as needed.
    pub fn new(sectors: u64, files: &[(&str, &'a [u8])]) -> Result<Self, &'static str> {
        if sectors > u32::MAX as u64 {
            return Err("the partition is too large for FAT32");
        }
        // The largest clusters, up to 4 KiB, of which there are enough
        let layout = |cluster: u64| {
            let space = sectors.checked_sub(RESERVED)?;
            // Each cluster takes 4 bytes in both copies of the table.
            let fat = (space / cluster + 2).div_ceil(SECTOR as u64 / 4);
            (space.checked_sub(2 * fat)? / cluster >= MIN_CLUSTERS).then_some((cluster, fat))
        };
        let (cluster, fat) = [8, 4, 2, 1].into_iter().find_map(layout).ok_or("the partition is too small for FAT32")?;

        let mut nodes = vec![Node { path: String::new(), data: None, first: 0, clusters: 0 }];
        for (path, _) in files {
            for (i, _) in path.match_indices('/') {
                if !nodes.iter().any(|n| n.path == path[..i]) {
                    nodes.push(Node { path: path[..i].to_string(), data: None, first: 0, clusters: 0 });
                }
            }
        }
        for (path, data) in files {
            if nodes.iter().any(|n| n.path.eq_ignore_ascii_case(path)) {
                return Err("two files have the same name");
            }
            if u32::try_from(data.len()).is_err() {
                return Err("a file is too large for FAT32");
            }
            nodes.push(Node { path: path.to_string(), data: Some(data), first: 0, clusters: 0 });
        }
        if nodes[1..].iter().any(|n| !(1..=255).contains(&split(&n.path).1.encode_utf16().count())) {
            return Err("a file name is empty or too long");
        }

        let mut volume = Self { sectors, cluster, fat, nodes };
        let mut next = 2;
        for i in 0..volume.nodes.len() {
            let size = volume.nodes[i].data.map_or_else(|| volume.directory(i).len(), |d| d.len());
            let clusters = size.div_ceil(cluster as usize * SECTOR) as u64;
            if next + clusters > 2 + volume.clusters() {
                return Err("the files do not fit into the partition");
            }
            let node = &mut volume.nodes[i];
            (node.first, node.clusters) = (if clusters > 0 { next as u32 } else { 0 }, clusters as u32);
            next += clusters;
        }
        Ok(volume)
    }

    fn clusters(&self) -> u64 {
        (self.sectors - RESERVED - 2 * self.fat) / self.cluster
    }

    /// The contents of a directory. Its size does not depend on `first`.
    fn directory(&self, index: usize) -> Vec<u8> {
        let path = &self.nodes[index].path;
        let mut out = Vec::new();
        if index > 0 {
            // For the root, the parent's cluster is given as 0.
            let parent = self.nodes.iter().skip(1).find(|n| n.path == split(path).0).map_or(0, |n| n.first);
            out.extend(entry(b".          ", DIRECTORY, self.nodes[index].first, 0));
            out.extend(entry(b"..         ", DIRECTORY, parent, 0));
        }
        for (i, n) in self.nodes.iter().enumerate().skip(1) {
            let (parent, name) = split(&n.path);
            if parent != path {
                continue;
            }
            let short = short_name(name).unwrap_or_else(|| {
                let short: [u8; 11] = format!("{i:07}~   ").into_bytes().try_into().unwrap();
                let sum = short.iter().fold(0u8, |s, &b| s.rotate_right(1).wrapping_add(b));
                // 13 letters in each entry, the last part first
                let mut letters: Vec<u16> = name.encode_utf16().collect();
                if letters.len() % 13 != 0 {
                    letters.push(0);
                }
                letters.resize(letters.len().next_multiple_of(13), 0xFFFF);
                let parts = letters.len() / 13;
                for (k, part) in letters.chunks(13).enumerate().rev() {
                    let mut e = [0; 32];
                    e[0] = k as u8 + 1 | if k + 1 == parts { 0x40 } else { 0 };
                    (e[11], e[13]) = (LONG_NAME, sum);
                    let places = (1..11).step_by(2).chain((14..26).step_by(2)).chain([28, 30]);
                    places.zip(part).for_each(|(at, c)| put(&mut e, at, &c.to_le_bytes()));
                    out.extend(e);
                }
                short
            });
            let kind = if n.data.is_some() { FILE } else { DIRECTORY };
            out.extend(entry(&short, kind, n.first, n.data.map_or(0, |d| d.len() as u32)));
        }
        out.resize(out.len().next_multiple_of(self.cluster as usize * SECTOR).max(self.cluster as usize * SECTOR), 0);
        out
    }

    /// Write everything to the partition that begins at sector `start` of the
    /// disk. `write` gets a sector of the disk and one or more whole sectors.
    pub fn write<E>(&self, start: u64, mut write: impl FnMut(u64, &[u8]) -> Result<(), E>) -> Result<(), E> {
        let used: u32 = self.nodes.iter().map(|n| n.clusters).sum();

        let mut table: Vec<u8> = [0x0FFF_FFF8, LAST].iter().flat_map(|v| v.to_le_bytes()).collect();
        for n in self.nodes.iter().filter(|n| n.clusters > 0) {
            let end = n.first + n.clusters;
            table.extend((n.first + 1..end).chain([LAST]).flat_map(|v| v.to_le_bytes()));
        }
        table.resize(table.len().next_multiple_of(SECTOR), 0);
        let zeros = vec![0; 64 * SECTOR];
        for copy in 0..2 {
            let (at, end) = (start + RESERVED + copy * self.fat, start + RESERVED + (copy + 1) * self.fat);
            write(at, &table)?;
            let mut at = at + (table.len() / SECTOR) as u64;
            while at < end {
                let n = (end - at).min(64);
                write(at, &zeros[..n as usize * SECTOR])?;
                at += n;
            }
        }

        let data = start + RESERVED + 2 * self.fat;
        for (i, n) in self.nodes.iter().enumerate().filter(|(_, n)| n.clusters > 0) {
            let at = data + (n.first as u64 - 2) * self.cluster;
            let Some(contents) = n.data else {
                write(at, &self.directory(i))?;
                continue;
            };
            let (whole, rest) = contents.split_at(contents.len() / SECTOR * SECTOR);
            if !whole.is_empty() {
                write(at, whole)?;
            }
            if !rest.is_empty() {
                let mut last = [0; SECTOR];
                put(&mut last, 0, rest);
                write(at + (whole.len() / SECTOR) as u64, &last)?;
            }
        }

        // The start comes last: without it, this is not a file system yet.
        let mut head = vec![0; RESERVED as usize * SECTOR];
        for at in [0, 6 * SECTOR] {
            let b = &mut head[at..];
            put(b, 0, b"\xEB\x58\x90CERNE   ");
            put(b, 11, &(SECTOR as u16).to_le_bytes());
            b[13] = self.cluster as u8;
            b[14] = RESERVED as u8;
            b[16] = 2; // copies of the table
            b[21] = 0xF8; // a hard disk
            put(b, 24, &[63, 0, 255, 0]); // sectors and heads, for a BIOS
            put(b, 28, &(start as u32).to_le_bytes());
            put(b, 32, &(self.sectors as u32).to_le_bytes());
            put(b, 36, &(self.fat as u32).to_le_bytes());
            b[44] = 2; // where the root directory is
            b[48] = 1; // the sector with the hints
            b[50] = 6; // this copy
            put(b, 64, &[0x80, 0, 0x29]);
            put(b, 67, &table_id(&table).to_le_bytes());
            put(b, 71, b"NO NAME    FAT32   ");
            put(b, 510, &[0x55, 0xAA]);
            // Hints: free clusters, and where to look for the next one
            put(b, 512, b"RRaA");
            put(b, 512 + 484, b"rrAa");
            put(b, 512 + 488, &(self.clusters() as u32 - used).to_le_bytes());
            put(b, 512 + 492, &(used + 2).to_le_bytes());
            put(b, 512 + 510, &[0x55, 0xAA]);
        }
        write(start, &head)
    }
}

/// A serial number for the volume. It only has to differ between disks.
fn table_id(table: &[u8]) -> u32 {
    table.iter().fold(0x811C_9DC5, |h: u32, &b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;

    const START: u64 = 100;

    fn number(b: &[u8], at: usize, size: usize) -> usize {
        b[at..at + size].iter().rev().fold(0, |v, &b| v << 8 | b as usize)
    }
    /// Read it back, following the chains rather than what we know.
    struct Reader(Vec<u8>);
    impl Reader {
        fn chain(&self, first: usize) -> Vec<u8> {
            let (b, mut c, mut out) = (&self.0, first, Vec::new());
            let (cluster, fat) = (b[13] as usize * SECTOR, number(b, 36, 4) * SECTOR);
            let table = number(b, 14, 2) * SECTOR;
            while c < 0x0FFF_FFF8 {
                assert!(c >= 2);
                out.extend(&b[table + 2 * fat + (c - 2) * cluster..][..cluster]);
                assert_eq!(number(b, table + 4 * c, 4), number(b, table + fat + 4 * c, 4));
                c = number(b, table + 4 * c, 4);
            }
            out
        }
        fn list(&self, first: usize, path: &str, out: &mut BTreeMap<String, Vec<u8>>) {
            let (mut long, directory) = (Vec::new(), self.chain(first));
            for e in directory.chunks(32).take_while(|e| e[0] != 0) {
                if e[11] == LONG_NAME {
                    let places = (1..11).step_by(2).chain((14..26).step_by(2)).chain([28, 30]);
                    long.splice(0..0, places.map(|at| number(e, at, 2) as u16));
                    continue;
                }
                let short = String::from_utf8(e[..11].to_vec()).unwrap();
                let name = if long.is_empty() {
                    format!("{}.{}", short[..8].trim(), short[8..].trim()).trim_end_matches('.').to_string()
                } else {
                    String::from_utf16(long.split(|&c| c == 0).next().unwrap()).unwrap()
                };
                long.clear();
                if e[0] == b'.' {
                    continue;
                }
                let (first, size) = (number(e, 20, 2) << 16 | number(e, 26, 2), number(e, 28, 4));
                if e[11] == DIRECTORY {
                    self.list(first, &format!("{path}{name}/"), out);
                } else {
                    let data = if size == 0 { Vec::new() } else { self.chain(first)[..size].to_vec() };
                    out.insert(format!("{path}{name}"), data);
                }
            }
        }
    }
    fn write(volume: &Volume) -> Vec<u8> {
        // Filled with rubbish, as a used disk is
        let mut disk = vec![0xA5; volume.sectors as usize * SECTOR];
        let done = volume.write(START, |at, data| {
            assert_eq!(data.len() % SECTOR, 0);
            put(&mut disk, (at - START) as usize * SECTOR, data);
            Ok::<_, ()>(())
        });
        done.unwrap();
        disk
    }

    #[test]
    fn files_can_be_read_back() {
        let long: Vec<u8> = (0..100_000u32).map(|i| (i * 7 >> 3) as u8).collect();
        let many: Vec<String> = (0..100).map(|i| format!("cerne/bin/program-number-{i}")).collect();
        let mut files: Vec<(&str, &[u8])> = vec![
            ("EFI/BOOT/BOOTX64.EFI", &long),
            ("cerne/kernel", &long[..4096]),
            ("cerne/options.txt", b"keymap=br"),
            ("exactly-13-ab", b""),
            ("Ação.txt", b"1"),
        ];
        files.extend(many.iter().map(|n| (n.as_str(), n.as_bytes())));
        for (mib, cluster) in [(40, 1), (70, 2), (300, 8)] {
            let volume = Volume::new(mib << 11, &files).unwrap();
            assert_eq!(volume.cluster, cluster);
            let mut found = BTreeMap::new();
            Reader(write(&volume)).list(2, "", &mut found);
            assert_eq!(found.len(), files.len());
            for (path, data) in &files {
                assert!(found[*path] == *data, "{path}");
            }
        }
    }

    #[test]
    fn what_cannot_work_is_refused() {
        let bad = |sectors, files: &[(&str, &[u8])]| Volume::new(sectors, files).is_err();
        assert!(!bad(40 << 11, &[]));
        assert!(bad(0, &[]));
        assert!(bad(30 << 11, &[]));
        assert!(bad(1 << 32, &[]));
        assert!(bad(40 << 11, &[("a", &vec![0; 40 << 20])]));
        assert!(bad(40 << 11, &[("a//b", b"")]));
        assert!(bad(40 << 11, &[("a/b", b""), ("A/B", b"")]));
        assert!(bad(40 << 11, &[("a", b""), ("a/b", b"")]));
    }
}
