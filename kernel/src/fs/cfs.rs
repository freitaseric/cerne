//! CFS, a small persistent file system.
//!
//! ```text
//! block 0      superblock
//! block 1..    one bit per block, set when used
//! then         inode table, 64 bytes per inode
//! then         data
//! ```
//! Directories are files made of 64-byte entries. Changes go straight to disk,
//! ordered so that an ill-timed power cut leaks space rather than letting two
//! files share a block. There is no journal and no repair tool.
use super::{Entry, Kind, Node};
use crate::drivers::{BlockDevice, SECTOR};
use crate::sync::Mutex;
use abi::Errno;
use alloc::{boxed::Box, collections::BTreeMap, string::String, sync::{Arc, Weak}, vec, vec::Vec};

const BLOCK: usize = 4096;
const MAGIC: &[u8; 8] = b"CERNEFS1";
/// A disk is formatted only if it starts with this marker, so an unknown disk
/// is never overwritten.
pub const FORMAT_ME: &[u8; 8] = b"CERNEFMT";
const DIRECT: usize = 13;
const PER_BLOCK: usize = BLOCK / 4;
const MAX_SIZE: usize = (DIRECT + PER_BLOCK) * BLOCK;
const INODE: usize = 64;
const DIRENT: usize = 64;
const ROOT: u32 = 1;
const CACHED_BLOCKS: usize = 256;

type Block = [u8; BLOCK];

#[derive(Clone, Copy, Default)]
struct Inode {
    kind: u32, // 0 free, 1 file, 2 directory
    size: u32,
    /// DIRECT data blocks, then one block full of further block numbers.
    blocks: [u32; DIRECT + 1],
}

struct Volume {
    disk: Arc<dyn BlockDevice>,
    blocks: u32,
    inodes: u32,
    table: u32,
    data: u32,
    /// Where the last free block was found.
    hint: u32,
    /// Write-through block cache, with the time of last use.
    cache: BTreeMap<u32, (u64, Box<Block>)>,
    clock: u64,
    open: BTreeMap<u32, Weak<CfsNode>>,
}

fn get(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
}
fn put(b: &mut [u8], i: usize, v: u32) {
    b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
}

impl Volume {
    fn read(&mut self, n: u32) -> Result<&Block, Errno> {
        if n >= self.blocks {
            return Err(Errno::Io); // corrupt block number
        }
        self.clock += 1;
        if !self.cache.contains_key(&n) {
            let mut b = Box::new([0; BLOCK]);
            self.disk.read(n as u64 * (BLOCK / SECTOR) as u64, &mut b[..])?;
            self.insert(n, b);
        }
        let slot = self.cache.get_mut(&n).unwrap();
        slot.0 = self.clock;
        Ok(&slot.1)
    }
    fn insert(&mut self, n: u32, b: Box<Block>) {
        if self.cache.len() >= CACHED_BLOCKS {
            let oldest = *self.cache.iter().min_by_key(|(_, s)| s.0).unwrap().0;
            self.cache.remove(&oldest);
        }
        self.cache.insert(n, (self.clock, b));
    }
    fn write(&mut self, n: u32, b: Box<Block>) -> Result<(), Errno> {
        if n >= self.blocks {
            return Err(Errno::Io);
        }
        self.cache.remove(&n); // if the write fails, do not keep the old copy
        self.disk.write(n as u64 * (BLOCK / SECTOR) as u64, &b[..])?;
        self.clock += 1;
        self.insert(n, b);
        Ok(())
    }
    fn modify(&mut self, n: u32, f: impl FnOnce(&mut Block)) -> Result<(), Errno> {
        let mut b = Box::new(*self.read(n)?);
        f(&mut b);
        self.write(n, b)
    }

    fn inode(&mut self, n: u32) -> Result<Inode, Errno> {
        if n == 0 || n >= self.inodes {
            return Err(Errno::Io);
        }
        let b = self.read(self.table + n / (BLOCK / INODE) as u32)?;
        let raw = &b[n as usize % (BLOCK / INODE) * INODE..][..INODE];
        let mut i = Inode { kind: get(raw, 0), size: get(raw, 1), ..Default::default() };
        i.blocks.iter_mut().enumerate().for_each(|(k, b)| *b = get(raw, 2 + k));
        if i.size as usize > MAX_SIZE {
            return Err(Errno::Io);
        }
        Ok(i)
    }
    fn set_inode(&mut self, n: u32, i: &Inode) -> Result<(), Errno> {
        self.modify(self.table + n / (BLOCK / INODE) as u32, |b| {
            let raw = &mut b[n as usize % (BLOCK / INODE) * INODE..][..INODE];
            put(raw, 0, i.kind);
            put(raw, 1, i.size);
            i.blocks.iter().enumerate().for_each(|(k, &b)| put(raw, 2 + k, b));
        })
    }

    /// Find, mark and zero a free block, so that no old data shows through.
    fn alloc_block(&mut self) -> Result<u32, Errno> {
        let bits = (BLOCK * 8) as u32;
        let maps = self.blocks.div_ceil(bits);
        for k in 0..maps {
            let map = (self.hint / bits + k) % maps;
            let limit = (self.blocks - map * bits).min(bits) as usize;
            let Some(byte) = self.read(1 + map)?.iter().position(|&b| b != 0xFF) else { continue };
            let bit = byte * 8 + self.read(1 + map)?[byte].trailing_ones() as usize;
            if bit >= limit {
                continue;
            }
            self.modify(1 + map, |b| b[byte] |= 1 << (bit % 8))?;
            let n = map * bits + bit as u32;
            self.hint = n;
            self.write(n, Box::new([0; BLOCK]))?;
            return Ok(n);
        }
        Err(Errno::NoSpace)
    }
    fn free_block(&mut self, n: u32) -> Result<(), Errno> {
        if n < self.data || n >= self.blocks {
            return Err(Errno::Io); // never mark metadata as free
        }
        let bits = (BLOCK * 8) as u32;
        self.modify(1 + n / bits, |b| b[(n % bits / 8) as usize] &= !(1 << (n % 8)))
    }

    /// The disk block holding block `k` of a file. With `grow`, missing blocks
    /// are allocated; the caller then has to store the inode.
    fn block_of(&mut self, inode: &mut Inode, k: usize, grow: bool) -> Result<Option<u32>, Errno> {
        if k < DIRECT {
            if inode.blocks[k] == 0 && grow {
                inode.blocks[k] = self.alloc_block()?;
            }
            return Ok(Some(inode.blocks[k]).filter(|&b| b != 0));
        }
        let k = k - DIRECT;
        if k >= PER_BLOCK {
            return Err(Errno::TooBig);
        }
        if inode.blocks[DIRECT] == 0 {
            if !grow {
                return Ok(None);
            }
            inode.blocks[DIRECT] = self.alloc_block()?;
        }
        let list = inode.blocks[DIRECT];
        let mut n = get(self.read(list)?, k);
        if n == 0 && grow {
            n = self.alloc_block()?;
            self.modify(list, |b| put(b, k, n))?;
        }
        Ok(Some(n).filter(|&b| b != 0))
    }

    fn read_file(&mut self, ino: u32, at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        let mut inode = self.inode(ino)?;
        let len = (inode.size as u64).saturating_sub(at).min(buf.len() as u64) as usize;
        let mut done = 0;
        while done < len {
            let pos = at as usize + done;
            let n = (BLOCK - pos % BLOCK).min(len - done);
            let out = &mut buf[done..done + n];
            match self.block_of(&mut inode, pos / BLOCK, false)? {
                Some(b) => out.copy_from_slice(&self.read(b)?[pos % BLOCK..][..n]),
                None => out.fill(0), // a hole
            }
            done += n;
        }
        Ok(len)
    }

    fn write_file(&mut self, ino: u32, at: u64, data: &[u8]) -> Result<usize, Errno> {
        at.checked_add(data.len() as u64).filter(|&e| e <= MAX_SIZE as u64).ok_or(Errno::TooBig)?;
        let mut inode = self.inode(ino)?;
        let mut done = 0;
        let mut failure = None;
        while done < data.len() {
            let pos = at as usize + done;
            let n = (BLOCK - pos % BLOCK).min(data.len() - done);
            let step = self.block_of(&mut inode, pos / BLOCK, true).and_then(|b| {
                self.modify(b.unwrap(), |b| b[pos % BLOCK..][..n].copy_from_slice(&data[done..done + n]))
            });
            if let Err(e) = step {
                failure = Some(e);
                break;
            }
            done += n;
        }
        // Store the inode even after a failure: it may own new blocks already.
        if done > 0 {
            inode.size = inode.size.max((at as usize + done) as u32);
        }
        self.set_inode(ino, &inode)?;
        match failure {
            Some(e) if done == 0 && !data.is_empty() => Err(e),
            _ => Ok(done),
        }
    }

    /// Empty a file, and free its inode as well if asked to.
    fn clear(&mut self, ino: u32, free_inode: bool) -> Result<(), Errno> {
        let old = self.inode(ino)?;
        let kind = if free_inode { 0 } else { old.kind };
        // Forget the blocks before freeing them, never the other way round.
        self.set_inode(ino, &Inode { kind, ..Default::default() })?;
        let list = old.blocks[DIRECT];
        if list != 0 {
            let b = *self.read(list)?;
            for k in (0..PER_BLOCK).map(|k| get(&b, k)).filter(|&n| n != 0) {
                self.free_block(k)?;
            }
        }
        old.blocks.into_iter().filter(|&n| n != 0).try_for_each(|n| self.free_block(n))
    }

    /// Entries of a directory as (offset, inode, name).
    fn list(&mut self, dir: u32) -> Result<Vec<(u64, u32, String)>, Errno> {
        let inode = self.inode(dir)?;
        if inode.kind != 2 {
            return Err(Errno::NotDir);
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
    fn find(&mut self, dir: u32, name: &str) -> Result<(u64, u32), Errno> {
        self.list(dir)?.into_iter().find(|e| e.2 == name).map(|e| (e.0, e.1)).ok_or(Errno::NotFound)
    }

    fn create(&mut self, dir: u32, name: &str, kind: Kind) -> Result<u32, Errno> {
        let entries = self.list(dir)?;
        if entries.iter().any(|e| e.2 == name) {
            return Err(Errno::Exists);
        }
        let mut ino = ROOT + 1;
        while ino < self.inodes && self.inode(ino)?.kind != 0 {
            ino += 1;
        }
        if ino >= self.inodes {
            return Err(Errno::NoSpace);
        }
        let mut raw = [0; DIRENT];
        put(&mut raw, 0, ino);
        raw[4] = name.len() as u8;
        raw[5..5 + name.len()].copy_from_slice(name.as_bytes());
        // Reuse the first gap left by a deleted entry, else append.
        let at = (0u64..).map(|i| i * DIRENT as u64).zip(entries.iter().map(|e| Some(e.0)).chain(core::iter::repeat(None)));
        let at = at.into_iter().find(|(want, have)| *have != Some(*want)).unwrap().0;

        self.set_inode(ino, &Inode { kind: if kind == Kind::Dir { 2 } else { 1 }, ..Default::default() })?;
        if let Err(e) = self.write_file(dir, at, &raw) {
            self.set_inode(ino, &Inode::default())?;
            return Err(e);
        }
        Ok(ino)
    }

    fn unlink(&mut self, dir: u32, name: &str) -> Result<(), Errno> {
        let (at, ino) = self.find(dir, name)?;
        if self.open.get(&ino).is_some_and(|w| w.strong_count() > 0) {
            return Err(Errno::Busy);
        }
        if self.inode(ino)?.kind == 2 && !self.list(ino)?.is_empty() {
            return Err(Errno::NotEmpty);
        }
        self.open.remove(&ino);
        self.write_file(dir, at, &[0; DIRENT])?;
        self.clear(ino, true)
    }
}

pub struct CfsNode {
    volume: Arc<Mutex<Volume>>,
    ino: u32,
    kind: Kind,
}

/// One CfsNode exists per open inode, so `unlink` can tell if a file is in use.
fn open(volume: &Arc<Mutex<Volume>>, v: &mut Volume, ino: u32) -> Result<Arc<dyn Node>, Errno> {
    if let Some(node) = v.open.get(&ino).and_then(Weak::upgrade) {
        return Ok(node);
    }
    let kind = match v.inode(ino)?.kind {
        1 => Kind::File,
        2 => Kind::Dir,
        _ => return Err(Errno::Io),
    };
    let node = Arc::new(CfsNode { volume: volume.clone(), ino, kind });
    v.open.retain(|_, w| w.strong_count() > 0);
    v.open.insert(ino, Arc::downgrade(&node));
    Ok(node)
}

impl CfsNode {
    /// Run a change and make sure it has reached the disk.
    fn change<R>(&self, f: impl FnOnce(&mut Volume) -> Result<R, Errno>) -> Result<R, Errno> {
        let mut v = self.volume.lock();
        let result = f(&mut v);
        v.disk.flush()?;
        result
    }
}

impl Node for CfsNode {
    fn kind(&self) -> Kind {
        self.kind
    }
    fn size(&self) -> u64 {
        self.volume.lock().inode(self.ino).map_or(0, |i| i.size as u64)
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        if self.kind == Kind::Dir {
            return Err(Errno::IsDir);
        }
        self.volume.lock().read_file(self.ino, at, buf)
    }
    fn write_at(&self, at: u64, data: &[u8]) -> Result<usize, Errno> {
        if self.kind == Kind::Dir {
            return Err(Errno::IsDir);
        }
        self.change(|v| v.write_file(self.ino, at, data))
    }
    fn truncate(&self) -> Result<(), Errno> {
        if self.kind == Kind::Dir {
            return Err(Errno::IsDir);
        }
        self.change(|v| v.clear(self.ino, false))
    }
    fn lookup(&self, name: &str) -> Result<Arc<dyn Node>, Errno> {
        let mut v = self.volume.lock();
        let ino = v.find(self.ino, name)?.1;
        open(&self.volume, &mut v, ino)
    }
    fn entries(&self) -> Result<Vec<Entry>, Errno> {
        let mut v = self.volume.lock();
        let list = v.list(self.ino)?;
        list.into_iter()
            .map(|(_, ino, name)| {
                let i = v.inode(ino)?;
                Ok(Entry { name, kind: if i.kind == 2 { Kind::Dir } else { Kind::File }, size: i.size as u64 })
            })
            .collect()
    }
    fn create(&self, name: &str, kind: Kind) -> Result<Arc<dyn Node>, Errno> {
        self.change(|v| {
            let ino = v.create(self.ino, name, kind)?;
            open(&self.volume, v, ino)
        })
    }
    fn unlink(&self, name: &str) -> Result<(), Errno> {
        self.change(|v| v.unlink(self.ino, name))
    }
}

fn format(disk: &dyn BlockDevice) -> Result<(), Errno> {
    let blocks = (disk.sectors() / (BLOCK / SECTOR) as u64).min(u32::MAX as u64) as u32;
    let maps = blocks.div_ceil((BLOCK * 8) as u32);
    let inodes = (blocks / 4).clamp(64, 65536).next_multiple_of((BLOCK / INODE) as u32);
    let table = 1 + maps;
    let data = table + inodes / (BLOCK / INODE) as u32;
    if data + 8 > blocks {
        return Err(Errno::NoSpace);
    }
    let write = |n: u32, b: &Block| disk.write(n as u64 * (BLOCK / SECTOR) as u64, b);
    for n in 1..data {
        let mut b = Box::new([0; BLOCK]);
        if n < table {
            // Metadata is in use from the start.
            let first = (n - 1) * (BLOCK * 8) as u32;
            (first..data.min(first + (BLOCK * 8) as u32)).for_each(|i| b[(i - first) as usize / 8] |= 1 << (i % 8));
        }
        if n == table {
            put(&mut b[INODE * ROOT as usize..], 0, 2);
        }
        write(n, &b)?;
    }
    disk.flush()?;
    // The superblock goes last, so an interrupted format is not mistaken for a
    // finished one.
    let mut b = Box::new([0; BLOCK]);
    b[..8].copy_from_slice(MAGIC);
    [blocks, inodes, table, data].into_iter().enumerate().for_each(|(i, v)| put(&mut b[..], 2 + i, v));
    write(0, &b)?;
    disk.flush()
}

/// Open the file system on `disk`. `NotFound` means it holds something else.
pub fn mount(disk: Arc<dyn BlockDevice>) -> Result<Arc<dyn Node>, Errno> {
    if disk.sectors() < (BLOCK / SECTOR) as u64 {
        return Err(Errno::NotFound);
    }
    let mut b = Box::new([0; BLOCK]);
    disk.read(0, &mut b[..])?;
    if &b[..8] == FORMAT_ME {
        crate::log!("cfs: formatting, as the disk's marker asks for");
        format(&*disk)?;
        disk.read(0, &mut b[..])?;
    }
    if &b[..8] != MAGIC {
        return Err(Errno::NotFound);
    }
    let [blocks, inodes, table, data] = [2, 3, 4, 5].map(|i| get(&b[..], i));
    let sane = blocks as u64 * (BLOCK / SECTOR) as u64 <= disk.sectors()
        && table as u64 == 1 + blocks.div_ceil((BLOCK * 8) as u32) as u64
        && data as u64 == table as u64 + inodes.div_ceil((BLOCK / INODE) as u32) as u64
        && data < blocks
        && inodes > ROOT;
    if !sane {
        return Err(Errno::Io);
    }
    let mut v = Volume { disk, blocks, inodes, table, data, hint: data, cache: BTreeMap::new(), clock: 0, open: BTreeMap::new() };
    if v.inode(ROOT)?.kind != 2 {
        return Err(Errno::Io);
    }
    Ok(Arc::new(CfsNode { volume: Arc::new(Mutex::new(v)), ino: ROOT, kind: Kind::Dir }))
}
