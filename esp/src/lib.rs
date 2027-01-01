//! Writes what UEFI starts a PC from: a disk with a GUID partition table
//! (`gpt`), and a FAT32 file system (`fat32`) in one of the partitions.
//! Everything is checked before the first write. Sectors have 512 bytes.
#![no_std]
extern crate alloc;

pub mod fat32;
pub mod gpt;

pub const SECTOR: usize = 512;

fn put(to: &mut [u8], at: usize, bytes: &[u8]) {
    to[at..at + bytes.len()].copy_from_slice(bytes);
}
