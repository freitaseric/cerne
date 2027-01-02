//! CFS, a small persistent file system that survives power cuts.
//!
//! ```text
//! block 0      superblock
//! block 1..    one bit per block, set when used
//! then         inode table, 64 bytes per inode
//! then         data, and among it the journal
//! ```
//! Directories are files made of 64-byte entries.
//!
//! A change is collected in memory. `commit` writes whole blocks of files
//! straight to their places, and everything else (bitmap, inodes, lists of
//! blocks, directories, smaller pieces of files) as one record into the
//! journal. The change counts from the moment that record is complete on the
//! disk. Its blocks go to their own places later, all at once, when the journal
//! is full: see `checkpoint`. `mount` repeats what the journal holds.
//!
//! This relies on two promises of the disk: what was written before a `flush`
//! survives a power cut, and a single sector is written completely or not at all.
//!
//! Disks with the older format `CERNEFS1`, which had no journal, are the same
//! otherwise, and get a journal when they are mounted.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

#[cfg(test)]
mod tests;

use abi::{Errno, NAME_MAX};
use alloc::{boxed::Box, collections::BTreeMap, string::String, vec, vec::Vec};

const SECTOR: usize = 512;
const BLOCK: usize = 4096;
const MAGIC_1: &[u8; 8] = b"CERNEFS1";
const MAGIC: &[u8; 8] = b"CERNEFS2";
/// A disk is formatted only if it starts with this marker, so an unknown disk
/// is never overwritten.
pub const FORMAT_ME: &[u8; 8] = b"CERNEFMT";

const DIRECT: usize = 13;
const PER_BLOCK: usize = BLOCK / 4;
/// Larger files need a list of lists of blocks.
const SHORT: u32 = ((DIRECT + PER_BLOCK) * BLOCK) as u32;
/// Sizes are stored in 32 bits, so this is 4 GiB minus one byte.
pub const MAX_SIZE: u64 = u32::MAX as u64;
/// Most bytes that one call of `write` takes.
pub const MAX_WRITE: usize = 32 << 10;
const INODE: usize = 64;
const DIRENT: usize = 64;
pub const ROOT: u32 = 1;
/// This inode holds the blocks of a deleted file while they are being freed,
/// if they are too many for one record. Its `time` counts the blocks left.
const TRASH: u32 = 0;

const FREE: u32 = 0;
const FILE: u32 = 1;
const DIR: u32 = 2;
/// Inodes count seconds from the start of 2020, in 30 bits: until 2054.
const EPOCH: u64 = 1_577_836_800;
const MAX_TIME: u32 = (1 << 30) - 1;

const CACHED_BLOCKS: usize = 256;
/// Blocks in the journal. The cache has to have room for all of them.
const MIN_JOURNAL: u32 = 64;
const MAX_JOURNAL: u32 = CACHED_BLOCKS as u32;
/// Long changes are split into records of about this many blocks. No other
/// change comes near `MIN_JOURNAL`. In the tests, all deletions are long.
const LONG_RECORD: usize = if cfg!(test) { 3 } else { 24 };
const MARKER_MAGIC: &[u8; 8] = b"CERNEJNL";
const RECORD_MAGIC: &[u8; 8] = b"CERNEREC";
/// Where the lists of block numbers in the journal's marker and records start,
/// in 32-bit words
const LIST: usize = 8;

type Block = [u8; BLOCK];
type Result<T> = core::result::Result<T, Errno>;

/// `buf.len()` is a multiple of 512, and so is the unit of `sector`.
pub trait Disk {
    fn sectors(&self) -> u64;
    fn read(&self, sector: u64, buf: &mut [u8]) -> Result<()>;
    fn write(&self, sector: u64, data: &[u8]) -> Result<()>;
    /// Return once all earlier writes would survive a power cut.
    fn flush(&self) -> Result<()>;
}

pub struct Info {
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since 1970, 0 if unknown
    pub modified: u64,
}

#[derive(Clone, Copy, Default)]
struct Inode {
    kind: u32,
    time: u32,
    size: u32,
    /// DIRECT data blocks, then the list of the others, or the list of their
    /// lists if the size is above SHORT.
    blocks: [u32; DIRECT + 1],
}

struct Cached {
    used: u64,
    /// Newer than the disk; the journal has it.
    dirty: bool,
    data: Box<Block>,
}

pub struct Volume<D> {
    disk: D,
    /// Seconds since 1970
    now: fn() -> u64,
    blocks: u32,
    inodes: u32,
    table: u32,
    data: u32,
    free: u32,
    /// The bitmap block where the last free block was found
    map_hint: u32,
    /// No inode below this one is free.
    inode_hint: u32,
    /// Blocks as of the last commit, with the time of last use
    cache: BTreeMap<u32, Cached>,
    clock: u64,

    /// The change being made: whole blocks of files, which are written
    /// directly, and what goes through the journal
    direct: BTreeMap<u32, Box<Block>>,
    record: BTreeMap<u32, Box<Block>>,
    /// Blocks freed minus blocks allocated by it
    freed: i64,
    /// The record must not reach the disk before the direct blocks do.
    ordered: bool,

    /// The blocks of the journal. The first one, the marker, tells which record
    /// is the first that counts. Empty on an old disk without room for a journal.
    journal: Vec<u32>,
    /// The bitmap says that the journal's blocks are in use.
    claimed: bool,
    /// Where in `journal` the next record goes, and its number
    head: usize,
    sequence: u64,
}

fn get(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
}
fn put(b: &mut [u8], i: usize, v: u32) {
    b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}
fn get_long(b: &[u8], i: usize) -> u64 {
    get(b, i) as u64 | (get(b, i + 1) as u64) << 32
}
fn put_long(b: &mut [u8], i: usize, v: u64) {
    put(b, i, v as u32);
    put(b, i + 1, (v >> 32) as u32);
}
fn empty() -> Box<Block> {
    Box::new([0; BLOCK])
}
fn sector(block: u32) -> u64 {
    block as u64 * (BLOCK / SECTOR) as u64
}
/// Recognizes records that were written only in part.
fn checksum(sum: u64, b: &Block) -> u64 {
    b.chunks_exact(8).fold(sum, |sum, word| {
        (sum.rotate_left(5) ^ u64::from_le_bytes(word.try_into().unwrap())).wrapping_mul(0x9E37_79B9_7F4A_7C15)
    })
}

/// Write blocks, neighbours together.
fn write_blocks<'a>(disk: &impl Disk, blocks: impl Iterator<Item = (u32, &'a Block)>) -> Result<()> {
    let (mut first, mut run) = (0, Vec::with_capacity(MAX_WRITE));
    for (n, b) in blocks {
        if !run.is_empty() && (run.len() == MAX_WRITE || n != first + (run.len() / BLOCK) as u32) {
            disk.write(sector(first), &run)?;
            run.clear();
        }
        if run.is_empty() {
            first = n;
        }
        run.extend_from_slice(b);
    }
    if run.is_empty() { Ok(()) } else { disk.write(sector(first), &run) }
}

// Blocks, the journal and allocation
impl<D: Disk> Volume<D> {
    fn read_block(&mut self, n: u32) -> Result<&Block> {
        if n >= self.blocks {
            return Err(Errno::Io); // corrupt block number
        }
        if self.direct.contains_key(&n) {
            return Ok(&self.direct[&n]);
        }
        if self.record.contains_key(&n) {
            return Ok(&self.record[&n]);
        }
        self.clock += 1;
        if !self.cache.contains_key(&n) {
            let mut b = empty();
            self.disk.read(sector(n), &mut b[..])?;
            self.keep(n, b, false);
        }
        let slot = self.cache.get_mut(&n).unwrap();
        slot.used = self.clock;
        Ok(&slot.data)
    }
    fn keep(&mut self, n: u32, data: Box<Block>, dirty: bool) {
        if self.cache.len() >= CACHED_BLOCKS {
            let clean = self.cache.iter().filter(|(_, c)| !c.dirty);
            if let Some(oldest) = clean.min_by_key(|(_, c)| c.used).map(|(&n, _)| n) {
                self.cache.remove(&oldest);
            }
        }
        self.cache.insert(n, Cached { used: self.clock, dirty, data });
    }
    /// Change a block as part of the current change.
    fn modify(&mut self, n: u32, direct: bool, f: impl FnOnce(&mut Block)) -> Result<()> {
        let known = if direct { &self.direct } else { &self.record }.contains_key(&n);
        let b = if known { None } else { Some(Box::new(*self.read_block(n)?)) };
        let change = if direct { &mut self.direct } else { &mut self.record };
        f(change.entry(n).or_insert_with(|| b.unwrap()));
        Ok(())
    }

    /// Carry out a change and make it permanent, or leave everything as it was.
    fn change<R>(&mut self, f: impl FnOnce(&mut Self) -> Result<R>) -> Result<R> {
        self.finish()?;
        let result = f(self).and_then(|r| self.commit().map(|_| r));
        if result.is_err() {
            self.roll_back();
        }
        result
    }
    fn roll_back(&mut self) {
        self.direct.clear();
        self.record.clear();
        (self.freed, self.ordered) = (0, false);
        self.inode_hint = ROOT + 1;
    }
    /// Make the current change permanent. After an error, `roll_back` must follow.
    fn commit(&mut self) -> Result<()> {
        if self.direct.keys().any(|n| self.cache.get(n).is_some_and(|c| c.dirty)) {
            // Repeating the journal would bring back what was in this block
            // before it became part of a file.
            self.checkpoint()?;
        }
        for n in self.direct.keys() {
            self.cache.remove(n); // if writing fails, do not keep the old copy
        }
        write_blocks(&self.disk, self.direct.iter().map(|(&n, b)| (n, &**b)))?;
        if self.ordered && !self.direct.is_empty() {
            self.disk.flush()?;
        }
        let journaled = !self.journal.is_empty();
        if journaled {
            self.write_record()?;
        } else {
            // Only what is safe without a journal gets here; see `need_journal`.
            write_blocks(&self.disk, self.record.iter().map(|(&n, b)| (n, &**b)))?;
            self.disk.flush()?;
        }
        for (n, b) in core::mem::take(&mut self.direct) {
            self.keep(n, b, false);
        }
        for (n, b) in core::mem::take(&mut self.record) {
            self.keep(n, b, journaled);
        }
        self.free = (self.free as i64 + self.freed) as u32;
        (self.freed, self.ordered) = (0, false);
        Ok(())
    }
    /// A record is a block that lists block numbers, then those blocks.
    fn write_record(&mut self) -> Result<()> {
        if self.record.is_empty() {
            return Ok(()); // such as renaming a file to its own name
        }
        let len = 1 + self.record.len();
        if self.head + len > self.journal.len() {
            self.checkpoint()?;
            if self.head + len > self.journal.len() {
                return Err(Errno::TooBig);
            }
        }
        let mut b = empty();
        b[..8].copy_from_slice(RECORD_MAGIC);
        put_long(&mut b[..], 2, self.sequence);
        put(&mut b[..], 4, self.record.len() as u32);
        self.record.keys().enumerate().for_each(|(i, &n)| put(&mut b[..], LIST + i, n));
        let sum = self.record.values().fold(checksum(0, &b), |sum, b| checksum(sum, b));
        put_long(&mut b[..], 6, sum);
        let slots = self.journal[self.head..].iter().copied();
        write_blocks(&self.disk, slots.zip(core::iter::once(&*b).chain(self.record.values().map(|b| &**b))))?;
        self.disk.flush()?;
        self.head += len;
        self.sequence += 1;
        Ok(())
    }
    /// Bring all blocks to their places, so that the journal can start over.
    fn checkpoint(&mut self) -> Result<()> {
        write_blocks(&self.disk, self.cache.iter().filter(|(_, c)| c.dirty).map(|(&n, c)| (n, &*c.data)))?;
        self.disk.flush()?;
        // No old record may count once a new one has overwritten a part of them.
        // If this fails, nobody knows which marker is there, so no record may
        // follow before the next attempt: leave no room for one.
        self.head = self.journal.len();
        self.write_marker()?;
        self.disk.flush()?;
        self.cache.values_mut().for_each(|c| c.dirty = false);
        self.head = 1;
        Ok(())
    }
    fn write_marker(&self) -> Result<()> {
        let mut b = empty();
        b[..8].copy_from_slice(MARKER_MAGIC);
        put_long(&mut b[..], 2, self.sequence);
        put(&mut b[..], 4, self.journal.len() as u32);
        self.journal.iter().enumerate().for_each(|(i, &n)| put(&mut b[..], LIST + i, n));
        self.disk.write(sector(self.journal[0]), &b[..])
    }
    /// Read the journal at `marker` and repeat what it holds.
    fn replay(&mut self, marker: u32) -> Result<()> {
        let b = *self.read_block(marker)?;
        let len = get(&b, 4);
        if &b[..8] != MARKER_MAGIC || !(MIN_JOURNAL..=MAX_JOURNAL).contains(&len) {
            return Err(Errno::Io);
        }
        self.journal = (0..len as usize).map(|i| get(&b, LIST + i)).collect();
        if self.journal[0] != marker || self.journal.iter().any(|n| !(self.data..self.blocks).contains(n)) {
            return Err(Errno::Io);
        }
        self.sequence = get_long(&b, 2);
        self.head = 1;
        while let Some(record) = self.read_record()? {
            self.head += 1 + record.len();
            self.sequence += 1;
            for (n, b) in record {
                self.keep(n, b, true);
            }
        }
        if self.head > 1 {
            // If this fails, the journal goes on where it ends.
            let _ = self.checkpoint();
        }
        Ok(())
    }
    /// The record at `head`, if there is a complete one with the next number
    fn read_record(&mut self) -> Result<Option<Vec<(u32, Box<Block>)>>> {
        let Some(slots) = self.journal.get(self.head..).filter(|s| !s.is_empty()) else { return Ok(None) };
        let mut b = empty();
        self.disk.read(sector(slots[0]), &mut b[..])?;
        let (sum, len) = (get_long(&b[..], 6), get(&b[..], 4) as usize);
        if &b[..8] != RECORD_MAGIC || get_long(&b[..], 2) != self.sequence || len >= slots.len() {
            return Ok(None);
        }
        put_long(&mut b[..], 6, 0);
        let mut actual = checksum(0, &b);
        let mut record = Vec::new();
        for (i, &slot) in slots[1..=len].iter().enumerate() {
            let mut data = empty();
            self.disk.read(sector(slot), &mut data[..])?;
            actual = checksum(actual, &data);
            record.push((get(&b[..], LIST + i), data));
        }
        Ok((actual == sum).then_some(record))
    }

    /// Give a disk of the older format a journal, in free blocks. Until the
    /// superblock is written, in one sector, nothing else has changed. If there
    /// is no room, the disk stays as it is.
    fn add_journal(&mut self) -> Result<()> {
        let len = (self.blocks / 64).clamp(MIN_JOURNAL, MAX_JOURNAL).min(self.free);
        if len < MIN_JOURNAL {
            return Ok(());
        }
        let mut slots = Vec::new();
        for n in self.data..self.blocks {
            if slots.len() == len as usize {
                break;
            }
            if !self.is_used(n)? {
                slots.push(n);
            }
        }
        // What is in these blocks now could look like records.
        write_blocks(&self.disk, slots.iter().map(|&n| (n, &[0; BLOCK])))?;
        (self.journal, self.claimed, self.head, self.sequence) = (slots, false, 1, 1);
        let result = self.write_marker().and_then(|_| self.disk.flush()).and_then(|_| {
            let mut b = [0; SECTOR];
            b[..8].copy_from_slice(MAGIC);
            let fields = [self.blocks, self.inodes, self.table, self.data, self.journal[0]];
            fields.into_iter().enumerate().for_each(|(i, v)| put(&mut b, 2 + i, v));
            self.disk.write(0, &b)?;
            self.disk.flush()
        });
        result.inspect_err(|_| self.journal.clear())
    }
    /// Mark the journal's blocks as used.
    fn claim_journal(&mut self) -> Result<()> {
        for i in 0..self.journal.len() {
            if !self.is_used(self.journal[i])? {
                self.mark(self.journal[i], true)?;
            }
            if self.record.len() >= LONG_RECORD {
                self.commit()?;
            }
        }
        self.commit()?;
        self.claimed = true;
        Ok(())
    }
    /// Finish what a power cut or an error interrupted, or what had no room
    /// earlier: adding the journal, or deleting a large file.
    fn finish(&mut self) -> Result<()> {
        if self.journal.is_empty() {
            self.add_journal()?;
        }
        let claimed = if self.claimed || self.journal.is_empty() { Ok(()) } else { self.claim_journal() };
        claimed.and_then(|_| self.empty_trash()).inspect_err(|_| self.roll_back())
    }
    /// Without a journal, only changes that lose nothing but space when they
    /// stop halfway are allowed. They are enough to make room for one.
    fn need_journal(&self) -> Result<()> {
        if self.journal.is_empty() { Err(Errno::NoSpace) } else { Ok(()) }
    }

    fn is_used(&mut self, n: u32) -> Result<bool> {
        let bits = (BLOCK * 8) as u32;
        Ok(self.read_block(1 + n / bits)?[(n % bits / 8) as usize] & 1 << (n % 8) != 0)
    }
    fn mark(&mut self, n: u32, used: bool) -> Result<()> {
        let bits = (BLOCK * 8) as u32;
        self.modify(1 + n / bits, false, |b| {
            let (byte, bit) = (&mut b[(n % bits / 8) as usize], 1 << (n % 8));
            if used { *byte |= bit } else { *byte &= !bit }
        })?;
        self.freed += if used { -1 } else { 1 };
        Ok(())
    }
    /// Take a free block. It reads as zeros, so that no old data shows through.
    fn alloc(&mut self, direct: bool) -> Result<u32> {
        self.need_journal()?;
        let bits = (BLOCK * 8) as u32;
        let maps = self.blocks.div_ceil(bits);
        for k in 0..maps {
            let map = (self.map_hint + k) % maps;
            let limit = (self.blocks - map * bits).min(bits) as usize;
            let bitmap = self.read_block(1 + map)?;
            let Some(byte) = bitmap.iter().position(|&b| b != 0xFF) else { continue };
            let bit = byte * 8 + bitmap[byte].trailing_ones() as usize;
            if bit >= limit {
                continue;
            }
            self.map_hint = map;
            let n = map * bits + bit as u32;
            self.mark(n, true)?;
            if direct {
                self.direct.insert(n, empty());
                self.ordered = true;
            } else {
                self.record.insert(n, empty());
            }
            return Ok(n);
        }
        Err(Errno::NoSpace)
    }
    fn free_block(&mut self, n: u32) -> Result<()> {
        // On a damaged disk, never mark metadata as free nor count a block twice.
        if (self.data..self.blocks).contains(&n) && self.is_used(n)? { self.mark(n, false) } else { Ok(()) }
    }
}

// Files
impl<D: Disk> Volume<D> {
    fn inode(&mut self, n: u32) -> Result<Inode> {
        if n >= self.inodes {
            return Err(Errno::Io);
        }
        let b = self.read_block(self.table + n / (BLOCK / INODE) as u32)?;
        let raw = &b[n as usize % (BLOCK / INODE) * INODE..][..INODE];
        let mut i = Inode { kind: get(raw, 0) & 3, time: get(raw, 0) >> 2, size: get(raw, 1), ..Default::default() };
        i.blocks.iter_mut().enumerate().for_each(|(k, b)| *b = get(raw, 2 + k));
        Ok(i)
    }
    fn set_inode(&mut self, n: u32, i: &Inode) -> Result<()> {
        self.modify(self.table + n / (BLOCK / INODE) as u32, false, |b| {
            let raw = &mut b[n as usize % (BLOCK / INODE) * INODE..][..INODE];
            put(raw, 0, i.kind | i.time << 2);
            put(raw, 1, i.size);
            i.blocks.iter().enumerate().for_each(|(k, &b)| put(raw, 2 + k, b));
        })
    }
    fn time(&self) -> u32 {
        (self.now)().saturating_sub(EPOCH).min(MAX_TIME as u64) as u32
    }

    /// Entry `i` of a list of blocks. A missing block is allocated if `grow`
    /// says how it will be written.
    fn list_entry(&mut self, list: u32, i: usize, grow: Option<bool>) -> Result<u32> {
        let n = get(self.read_block(list)?, i);
        let (0, Some(direct)) = (n, grow) else { return Ok(n) };
        let n = self.alloc(direct)?;
        self.modify(list, false, |b| put(b, i, n))?;
        Ok(n)
    }
    /// The disk block holding block `k` of a file, 0 for a hole. With `grow`, as
    /// above, the caller has to store the inode afterwards.
    fn block_of(&mut self, inode: &mut Inode, k: usize, grow: Option<bool>) -> Result<u32> {
        let list = grow.map(|_| false);
        let slot = k.min(DIRECT);
        if let (0, Some(direct)) = (inode.blocks[slot], if k < DIRECT { grow } else { list }) {
            inode.blocks[slot] = self.alloc(direct)?;
        }
        let mut n = inode.blocks[slot];
        if k < DIRECT || n == 0 {
            return Ok(n);
        }
        let k = k - DIRECT;
        if inode.size > SHORT {
            n = self.list_entry(n, k / PER_BLOCK, list)?;
        }
        if n == 0 { Ok(0) } else { self.list_entry(n, k % PER_BLOCK, grow) }
    }

    fn read_file(&mut self, ino: u32, at: u64, buf: &mut [u8]) -> Result<usize> {
        let mut inode = self.inode(ino)?;
        let len = (inode.size as u64).saturating_sub(at).min(buf.len() as u64) as usize;
        let mut done = 0;
        while done < len {
            let pos = at as usize + done;
            let n = (BLOCK - pos % BLOCK).min(len - done);
            let out = &mut buf[done..done + n];
            match self.block_of(&mut inode, pos / BLOCK, None)? {
                0 => out.fill(0),
                b => out.copy_from_slice(&self.read_block(b)?[pos % BLOCK..][..n]),
            }
            done += n;
        }
        Ok(len)
    }
    fn write_file(&mut self, ino: u32, at: u64, data: &[u8]) -> Result<()> {
        let end = at.checked_add(data.len() as u64).filter(|&e| e <= MAX_SIZE).ok_or(Errno::TooBig)? as u32;
        let mut inode = self.inode(ino)?;
        if end > inode.size {
            if inode.size <= SHORT && end > SHORT && inode.blocks[DIRECT] != 0 {
                // What was the list becomes the first one in a list of lists.
                let lists = self.alloc(false)?;
                self.modify(lists, false, |b| put(b, 0, inode.blocks[DIRECT]))?;
                inode.blocks[DIRECT] = lists;
            }
            inode.size = end;
            self.ordered = true;
        }
        inode.time = self.time();
        let mut done = 0;
        while done < data.len() {
            let pos = at as usize + done;
            let n = (BLOCK - pos % BLOCK).min(data.len() - done);
            let whole = n == BLOCK;
            let block = self.block_of(&mut inode, pos / BLOCK, Some(whole))?;
            if whole {
                self.direct.entry(block).or_insert_with(empty); // no need to read it
            }
            self.modify(block, whole, |b| b[pos % BLOCK..][..n].copy_from_slice(&data[done..done + n]))?;
            done += n;
        }
        self.set_inode(ino, &inode)
    }

    /// Empty a file. What stays is an inode of this kind. Has to be the last
    /// step of a change, as it may take several records.
    fn clear(&mut self, ino: u32, kind: u32) -> Result<()> {
        let mut old = self.inode(ino)?;
        let time = if kind == FREE { 0 } else { self.time() };
        self.set_inode(ino, &Inode { kind, time, ..Default::default() })?;
        if self.journal.is_empty() {
            self.commit()?; // forget the blocks before freeing them
        }
        if kind == FREE {
            self.inode_hint = self.inode_hint.min(ino);
        }
        old.time = old.size.div_ceil(BLOCK as u32);
        self.free_blocks(old, false)
    }
    /// Free all blocks of a deleted file, from the last one to the first.
    fn free_blocks(&mut self, mut old: Inode, mut in_trash: bool) -> Result<()> {
        while old.time > 0 {
            if self.record.len() >= LONG_RECORD {
                if !self.journal.is_empty() {
                    self.set_inode(TRASH, &old)?;
                    in_trash = true;
                }
                self.commit()?;
            }
            old.time -= 1;
            let k = old.time as usize;
            let block = self.block_of(&mut old, k, None)?;
            if block != 0 {
                self.free_block(block)?;
            }
            // With the first block of a list, the list goes as well.
            let Some(k) = k.checked_sub(DIRECT).filter(|k| k % PER_BLOCK == 0) else { continue };
            let top = old.blocks[DIRECT];
            if top != 0 && old.size > SHORT {
                let list = self.list_entry(top, k / PER_BLOCK, None)?;
                if list != 0 {
                    self.free_block(list)?;
                }
            }
            if top != 0 && k == 0 {
                self.free_block(top)?;
            }
        }
        if in_trash { self.set_inode(TRASH, &Inode::default()) } else { Ok(()) }
    }
    fn empty_trash(&mut self) -> Result<()> {
        let old = self.inode(TRASH)?;
        if old.time == 0 {
            return Ok(());
        }
        self.free_blocks(old, true)?;
        self.commit()
    }

    /// Entries of a directory as (offset, inode, name).
    fn entries(&mut self, dir: u32) -> Result<Vec<(u64, u32, String)>> {
        let inode = self.inode(dir)?;
        if inode.kind != DIR {
            return Err(Errno::NotDir);
        }
        if inode.size > SHORT {
            return Err(Errno::Io); // there are not that many inodes
        }
        let mut raw = vec![0; inode.size as usize];
        self.read_file(dir, 0, &mut raw)?;
        let mut out = Vec::new();
        for (i, e) in raw.chunks_exact(DIRENT).enumerate() {
            let ino = get(e, 0);
            if ino != 0 {
                let name = e[5..].get(..e[4] as usize).ok_or(Errno::Io)?;
                out.push(((i * DIRENT) as u64, ino, String::from_utf8_lossy(name).into_owned()));
            }
        }
        Ok(out)
    }
    fn entry(&mut self, dir: u32, name: &str) -> Result<(u64, u32)> {
        self.entries(dir)?.into_iter().find(|e| e.2 == name).map(|e| (e.0, e.1)).ok_or(Errno::NotFound)
    }
    fn write_entry(&mut self, dir: u32, at: u64, name: &str, ino: u32) -> Result<()> {
        if name.len() > NAME_MAX {
            return Err(Errno::Invalid);
        }
        let mut raw = [0; DIRENT];
        put(&mut raw, 0, ino);
        raw[4] = name.len() as u8;
        raw[5..5 + name.len()].copy_from_slice(name.as_bytes());
        self.write_file(dir, at, &raw)
    }
    /// Put an entry into the first gap left by a deleted one, else at the end.
    fn add_entry(&mut self, dir: u32, name: &str, ino: u32) -> Result<()> {
        let entries = self.entries(dir)?;
        let gap = entries.iter().enumerate().position(|(i, e)| e.0 != (i * DIRENT) as u64);
        self.write_entry(dir, (gap.unwrap_or(entries.len()) * DIRENT) as u64, name, ino)
    }
}

// What the kernel uses. Each change is permanent when its call returns, and
// after a power cut it has either happened completely or not at all; the
// contents of a file that is overwritten in place may be partly old.
impl<D: Disk> Volume<D> {
    /// Open the file system on `disk`. `NotFound` means it holds something else.
    pub fn mount(disk: D, now: fn() -> u64) -> Result<Self> {
        if disk.sectors() < sector(1) {
            return Err(Errno::NotFound);
        }
        let mut b = empty();
        disk.read(0, &mut b[..])?;
        if &b[..8] == FORMAT_ME {
            format(&disk)?;
            disk.read(0, &mut b[..])?;
        }
        if &b[..8] != MAGIC && &b[..8] != MAGIC_1 {
            return Err(Errno::NotFound);
        }
        let [blocks, inodes, table, data, marker] = [2, 3, 4, 5, 6].map(|i| get(&b[..], i));
        let maps = blocks.div_ceil((BLOCK * 8) as u32);
        let sane = sector(blocks) <= disk.sectors()
            && table as u64 == 1 + maps as u64
            && data as u64 == table as u64 + inodes.div_ceil((BLOCK / INODE) as u32) as u64
            && data < blocks
            && inodes > ROOT;
        if !sane {
            return Err(Errno::Io);
        }
        let mut v = Self {
            disk, now, blocks, inodes, table, data,
            free: 0, map_hint: 0, inode_hint: ROOT + 1, cache: BTreeMap::new(), clock: 0,
            direct: BTreeMap::new(), record: BTreeMap::new(), freed: 0, ordered: false,
            journal: Vec::new(), claimed: false, head: 0, sequence: 0,
        };
        if &b[..8] == MAGIC {
            v.replay(marker)?;
        }
        if v.inode(ROOT)?.kind != DIR {
            return Err(Errno::Io);
        }
        for map in 0..maps {
            let used: u32 = v.read_block(1 + map)?.iter().map(|b| b.count_ones()).sum();
            v.free += (blocks - map * (BLOCK * 8) as u32).min((BLOCK * 8) as u32).saturating_sub(used);
        }
        // If this fails, the next change tries again. Reading works anyway.
        let _ = v.finish();
        Ok(v)
    }
    /// False on a disk of the older format that is too full to get a journal.
    /// Until something is deleted, nothing can be added or renamed there.
    pub fn has_journal(&self) -> bool {
        !self.journal.is_empty()
    }
    /// Bytes in total and free
    pub fn space(&self) -> (u64, u64) {
        (self.blocks as u64 * BLOCK as u64, self.free as u64 * BLOCK as u64)
    }

    pub fn info(&mut self, ino: u32) -> Result<Info> {
        let i = self.inode(ino)?;
        if i.kind != FILE && i.kind != DIR {
            return Err(Errno::Io);
        }
        let modified = if i.time == 0 { 0 } else { EPOCH + i.time as u64 };
        Ok(Info { is_dir: i.kind == DIR, size: i.size as u64, modified })
    }
    /// Names and inodes
    pub fn list(&mut self, dir: u32) -> Result<Vec<(String, u32)>> {
        Ok(self.entries(dir)?.into_iter().map(|(_, ino, name)| (name, ino)).collect())
    }
    pub fn find(&mut self, dir: u32, name: &str) -> Result<u32> {
        self.entry(dir, name).map(|e| e.1)
    }
    pub fn read(&mut self, ino: u32, at: u64, buf: &mut [u8]) -> Result<usize> {
        self.read_file(ino, at, buf)
    }
    /// Write at most `MAX_WRITE` bytes, and fewer if the disk gets full.
    /// Returns how many.
    pub fn write(&mut self, ino: u32, at: u64, data: &[u8]) -> Result<usize> {
        let mut len = data.len().min(MAX_WRITE);
        while len > 0 {
            match self.change(|v| v.write_file(ino, at, &data[..len])) {
                // Up to the last place where a block ends
                Err(Errno::NoSpace) => {
                    let end = (at + len as u64 - 1) / BLOCK as u64 * BLOCK as u64;
                    len = end.saturating_sub(at) as usize;
                    if len == 0 {
                        return Err(Errno::NoSpace);
                    }
                }
                other => return other.map(|_| len),
            }
        }
        Ok(0)
    }
    pub fn truncate(&mut self, ino: u32) -> Result<()> {
        self.change(|v| v.clear(ino, FILE))
    }
    pub fn create(&mut self, dir: u32, name: &str, is_dir: bool) -> Result<u32> {
        self.change(|v| {
            match v.entry(dir, name) {
                Err(Errno::NotFound) => {}
                other => return Err(other.err().unwrap_or(Errno::Exists)),
            }
            v.need_journal()?;
            let mut ino = v.inode_hint;
            while ino < v.inodes && v.inode(ino)?.kind != FREE {
                ino += 1;
            }
            if ino >= v.inodes {
                return Err(Errno::NoSpace);
            }
            v.inode_hint = ino;
            let (kind, time) = (if is_dir { DIR } else { FILE }, v.time());
            v.set_inode(ino, &Inode { kind, time, ..Default::default() })?;
            v.add_entry(dir, name, ino)?;
            Ok(ino)
        })
    }
    /// Delete a file or an empty directory.
    pub fn unlink(&mut self, dir: u32, name: &str) -> Result<()> {
        self.change(|v| {
            let (at, ino) = v.entry(dir, name)?;
            if v.inode(ino)?.kind == DIR && !v.entries(ino)?.is_empty() {
                return Err(Errno::NotEmpty);
            }
            v.write_entry(dir, at, "", 0)?;
            if v.journal.is_empty() {
                v.commit()?; // no name may refer to a free inode
            }
            v.clear(ino, FREE)
        })
    }
    /// Move a file or directory. A file may replace another file. The caller
    /// makes sure that a directory is not moved into itself.
    pub fn rename(&mut self, dir: u32, name: &str, to_dir: u32, to_name: &str) -> Result<()> {
        self.change(|v| {
            let (at, ino) = v.entry(dir, name)?;
            let replaced = match v.entry(to_dir, to_name) {
                Ok((_, same)) if same == ino => return Ok(()),
                Ok((_, old)) if v.inode(ino)?.kind == DIR || v.inode(old)?.kind == DIR => return Err(Errno::Exists),
                Ok(entry) => Some(entry),
                Err(Errno::NotFound) => None,
                Err(e) => return Err(e),
            };
            v.need_journal()?;
            match replaced {
                Some((at, _)) => v.write_entry(to_dir, at, to_name, ino)?,
                None => v.add_entry(to_dir, to_name, ino)?,
            }
            v.write_entry(dir, at, "", 0)?;
            replaced.map_or(Ok(()), |(_, old)| v.clear(old, FREE))
        })
    }
}

/// Write an empty file system in the older format; mounting adds the journal.
fn format(disk: &impl Disk) -> Result<()> {
    let bits = (BLOCK * 8) as u32;
    let blocks = (disk.sectors() / sector(1)).min(u32::MAX as u64) as u32;
    let maps = blocks.div_ceil(bits);
    let inodes = (blocks / 4).clamp(64, 65536).next_multiple_of((BLOCK / INODE) as u32);
    let table = 1 + maps;
    let data = table + inodes / (BLOCK / INODE) as u32;
    if data + MIN_JOURNAL + 8 > blocks {
        return Err(Errno::NoSpace);
    }
    for n in 1..data {
        let mut b = empty();
        if n < table {
            // Metadata is in use from the start.
            let first = (n - 1) * bits;
            (first..data.min(first + bits)).for_each(|i| b[(i - first) as usize / 8] |= 1 << (i % 8));
        }
        if n == table {
            put(&mut b[INODE * ROOT as usize..], 0, DIR);
        }
        disk.write(sector(n), &b[..])?;
    }
    disk.flush()?;
    // The superblock goes last, so an interrupted format is not mistaken for a
    // finished one.
    let mut b = empty();
    b[..8].copy_from_slice(MAGIC_1);
    [blocks, inodes, table, data].into_iter().enumerate().for_each(|(i, v)| put(&mut b[..], 2 + i, v));
    disk.write(0, &b[..])?;
    disk.flush()
}
