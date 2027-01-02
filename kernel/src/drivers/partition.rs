//! Partitions: parts of a disk that are used like disks of their own.
use super::{BlockDevice, SECTOR};
use abi::Errno;
use alloc::{sync::Arc, vec::Vec};
use esp::gpt::{self, Found};

/// What the partition table of a disk says, None if it has no valid one
pub fn list(disk: &dyn BlockDevice) -> Result<Option<Vec<Found>>, Errno> {
    gpt::partitions(disk.sectors(), |at, buf| disk.read(at, buf))
}

pub struct Partition {
    disk: Arc<dyn BlockDevice>,
    first: u64,
    sectors: u64,
}

impl Partition {
    /// The place must be on the disk, as it is for those from `list`.
    pub fn new(disk: Arc<dyn BlockDevice>, first: u64, sectors: u64) -> Arc<Self> {
        Arc::new(Self { disk, first, sectors })
    }
    /// The sector of the disk, if the request stays within the partition
    fn place(&self, sector: u64, len: usize) -> Result<u64, Errno> {
        let end = sector.checked_add(len.div_ceil(SECTOR) as u64);
        if end.is_some_and(|e| e <= self.sectors) { Ok(self.first + sector) } else { Err(Errno::Invalid) }
    }
}

impl BlockDevice for Partition {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read(&self, sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
        self.disk.read(self.place(sector, buf.len())?, buf)
    }
    fn write(&self, sector: u64, data: &[u8]) -> Result<(), Errno> {
        self.disk.write(self.place(sector, data.len())?, data)
    }
    fn flush(&self) -> Result<(), Errno> {
        self.disk.flush()
    }
}
