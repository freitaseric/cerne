//! /sys: the kernel's state as text files, generated when read.
use super::{Entry, Kind, Node};
use crate::{drivers, install, mm, sched};
use abi::Errno;
use alloc::{format, string::String, sync::Arc, vec::Vec};

type Report = (&'static str, fn() -> String);
const REPORTS: [Report; 5] = [
    ("options", crate::options), ("devices", drivers::report), ("memory", memory), ("tasks", sched::report),
    ("install", install::report),
];

fn memory() -> String {
    let (free, total) = mm::frame::stats();
    format!("total {} KiB\nfree {} KiB\n", total * 4, free * 4)
}

struct SysDir;
struct SysFile(fn() -> String);

pub fn new() -> Arc<dyn Node> {
    Arc::new(SysDir)
}

impl Node for SysDir {
    fn kind(&self) -> Kind {
        Kind::Dir
    }
    fn lookup(&self, name: &str) -> Result<Arc<dyn Node>, Errno> {
        let r = REPORTS.iter().find(|r| r.0 == name).ok_or(Errno::NotFound)?;
        Ok(Arc::new(SysFile(r.1)))
    }
    fn entries(&self) -> Result<Vec<Entry>, Errno> {
        Ok(REPORTS.iter().map(|r| Entry { name: r.0.into(), kind: Kind::File, size: 0 }).collect())
    }
}
impl Node for SysFile {
    fn kind(&self) -> Kind {
        Kind::File
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        Ok(super::read_slice((self.0)().as_bytes(), at, buf))
    }
}
