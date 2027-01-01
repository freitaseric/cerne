//! /dev: the devices that drivers have registered, as files.
use super::{Entry, Kind, Node};
use crate::drivers::{self, BlockDevice, CharDevice, Device, SECTOR};
use crate::sync::WaitQueue;
use abi::Errno;
use alloc::{sync::Arc, vec, vec::Vec};

struct DevDir;
struct CharNode(Arc<dyn CharDevice>);
/// Read-only: writing to a raw disk would corrupt the file system mounted on it.
struct BlockNode(Arc<dyn BlockDevice>);

pub fn new() -> Arc<dyn Node> {
    Arc::new(DevDir)
}

fn node(device: Device) -> Arc<dyn Node> {
    match device {
        Device::Char(d) => Arc::new(CharNode(d)),
        Device::Block(d) => Arc::new(BlockNode(d)),
    }
}

impl Node for DevDir {
    fn kind(&self) -> Kind {
        Kind::Dir
    }
    fn lookup(&self, name: &str) -> Result<Arc<dyn Node>, Errno> {
        drivers::device(name).map(node).ok_or(Errno::NotFound)
    }
    fn entries(&self) -> Result<Vec<Entry>, Errno> {
        Ok(drivers::devices()
            .into_iter()
            .map(|(name, d)| Entry { name, kind: Kind::File, size: node(d).size() })
            .collect())
    }
}

impl Node for CharNode {
    fn kind(&self) -> Kind {
        Kind::File
    }
    fn is_stream(&self) -> bool {
        true
    }
    fn queue(&self) -> Option<&WaitQueue> {
        self.0.queue()
    }
    fn is_ready(&self) -> bool {
        self.0.is_ready()
    }
    fn read_at(&self, _at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        self.0.read(buf)
    }
    fn write_at(&self, _at: u64, data: &[u8]) -> Result<usize, Errno> {
        self.0.write(data)
    }
    fn truncate(&self) -> Result<(), Errno> {
        Ok(())
    }
}

impl Node for BlockNode {
    fn kind(&self) -> Kind {
        Kind::File
    }
    fn size(&self) -> u64 {
        self.0.sectors() * SECTOR as u64
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        let n = (buf.len() as u64).min(self.size().saturating_sub(at)) as usize;
        if n == 0 {
            return Ok(0);
        }
        let skip = at as usize % SECTOR;
        let mut sectors = vec![0; (skip + n).next_multiple_of(SECTOR)];
        self.0.read(at / SECTOR as u64, &mut sectors)?;
        buf[..n].copy_from_slice(&sectors[skip..skip + n]);
        Ok(n)
    }
}
