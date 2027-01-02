//! The disk file system: connects the `cfs` library, which has the format and
//! the logic, to disks and open files.
use super::{Entry, Kind, Node};
use crate::drivers::{self, BlockDevice, Device};
use crate::sync::Mutex;
use ::cfs::{Disk, ROOT};
use abi::Errno;
use alloc::{collections::BTreeMap, sync::{Arc, Weak}, vec, vec::Vec};
use core::any::Any;

/// The first sector of a disk that `mount` is to format
pub fn marker() -> Vec<u8> {
    let mut sector = vec![0; drivers::SECTOR];
    sector[..8].copy_from_slice(::cfs::FORMAT_ME);
    sector
}

struct Raw(Arc<dyn BlockDevice>);
impl Disk for Raw {
    fn sectors(&self) -> u64 {
        self.0.sectors()
    }
    fn read(&self, sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
        self.0.read(sector, buf)
    }
    fn write(&self, sector: u64, data: &[u8]) -> Result<(), Errno> {
        self.0.write(sector, data)
    }
    fn flush(&self) -> Result<(), Errno> {
        self.0.flush()
    }
}

/// Seconds since 1970 by the computer's clock, 0 without one
pub fn now() -> u64 {
    let Some(Device::Char(clock)) = drivers::device("clock") else { return 0 };
    let mut text = [0; 19];
    if clock.read(&mut text) != Ok(text.len()) {
        return 0;
    }
    // "2027-01-01 13:05:09"
    let field = |at: usize| (text[at] - b'0') as u64 * 10 + (text[at + 1] - b'0') as u64;
    let [year, month, day, h, min, s] = [2, 5, 8, 11, 14, 17].map(field);
    // Every fourth year from 2000 to 2099 is a leap year.
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let leap_day = (year % 4 == 0 && month > 2) as u64;
    let days = year * 365 + year.div_ceil(4) + before[(month as usize).clamp(1, 12) - 1] + leap_day + day.max(1) - 1;
    946_684_800 + ((days * 24 + h) * 60 + min) * 60 + s
}

struct Volume {
    files: ::cfs::Volume<Raw>,
    open: BTreeMap<u32, Weak<CfsNode>>,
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
    let kind = if v.files.info(ino)?.is_dir { Kind::Dir } else { Kind::File };
    let node = Arc::new(CfsNode { volume: volume.clone(), ino, kind });
    v.open.retain(|_, w| w.strong_count() > 0);
    v.open.insert(ino, Arc::downgrade(&node));
    Ok(node)
}

impl Volume {
    fn check_unused(&self, ino: u32) -> Result<(), Errno> {
        if self.open.get(&ino).is_some_and(|w| w.strong_count() > 0) { Err(Errno::Busy) } else { Ok(()) }
    }
}

impl CfsNode {
    fn must_be_file(&self) -> Result<(), Errno> {
        if self.kind == Kind::Dir { Err(Errno::IsDir) } else { Ok(()) }
    }
}

impl Node for CfsNode {
    fn kind(&self) -> Kind {
        self.kind
    }
    fn size(&self) -> u64 {
        self.volume.lock().files.info(self.ino).map_or(0, |i| i.size)
    }
    fn modified(&self) -> u64 {
        self.volume.lock().files.info(self.ino).map_or(0, |i| i.modified)
    }
    fn space(&self) -> Result<(u64, u64), Errno> {
        Ok(self.volume.lock().files.space())
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        self.must_be_file()?;
        self.volume.lock().files.read(self.ino, at, buf)
    }
    fn write_at(&self, at: u64, data: &[u8]) -> Result<usize, Errno> {
        self.must_be_file()?;
        self.volume.lock().files.write(self.ino, at, data)
    }
    fn truncate(&self) -> Result<(), Errno> {
        self.must_be_file()?;
        self.volume.lock().files.truncate(self.ino)
    }
    fn lookup(&self, name: &str) -> Result<Arc<dyn Node>, Errno> {
        let mut v = self.volume.lock();
        let ino = v.files.find(self.ino, name)?;
        open(&self.volume, &mut v, ino)
    }
    fn entries(&self) -> Result<Vec<Entry>, Errno> {
        let mut v = self.volume.lock();
        let list = v.files.list(self.ino)?;
        list.into_iter()
            .map(|(name, ino)| {
                let i = v.files.info(ino)?;
                Ok(Entry { name, kind: if i.is_dir { Kind::Dir } else { Kind::File }, size: i.size })
            })
            .collect()
    }
    fn create(&self, name: &str, kind: Kind) -> Result<Arc<dyn Node>, Errno> {
        let mut v = self.volume.lock();
        let ino = v.files.create(self.ino, name, kind == Kind::Dir)?;
        open(&self.volume, &mut v, ino)
    }
    fn unlink(&self, name: &str) -> Result<(), Errno> {
        let mut v = self.volume.lock();
        let ino = v.files.find(self.ino, name)?;
        v.check_unused(ino)?;
        v.files.unlink(self.ino, name)
    }
    fn rename(&self, name: &str, dir: &dyn Node, new: &str) -> Result<(), Errno> {
        let to = (dir as &dyn Any).downcast_ref::<Self>().filter(|d| Arc::ptr_eq(&d.volume, &self.volume));
        let to = to.ok_or(Errno::OtherFileSystem)?.ino;
        let mut v = self.volume.lock();
        let ino = v.files.find(self.ino, name)?;
        match v.files.find(to, new) {
            Ok(old) if old != ino => v.check_unused(old)?,
            Ok(_) | Err(Errno::NotFound) => {}
            Err(e) => return Err(e),
        }
        v.files.rename(self.ino, name, to, new)
    }
}

/// Open the file system on `disk`. `NotFound` means it holds something else.
pub fn mount(disk: Arc<dyn BlockDevice>) -> Result<Arc<dyn Node>, Errno> {
    let files = ::cfs::Volume::mount(Raw(disk), now)?;
    if !files.has_journal() {
        crate::log!("cfs: this older disk is full; delete something to be able to add files");
    }
    let volume = Volume { files, open: BTreeMap::new() };
    Ok(Arc::new(CfsNode { volume: Arc::new(Mutex::new(volume)), ino: ROOT, kind: Kind::Dir }))
}
