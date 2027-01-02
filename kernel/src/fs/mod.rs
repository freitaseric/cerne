//! Virtual file system: one tree of names over any number of file systems.
pub mod cfs;
pub mod devfs;
pub mod ramfs;
pub mod sysfs;

use crate::sync::{Mutex, SpinLock, WaitQueue};
use abi::{Errno, NAME_MAX};
use alloc::{string::String, sync::Arc, vec::Vec};
use core::any::Any;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
}

pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
}

/// A file or directory. A file system implements what makes sense for it; the
/// defaults refuse the rest.
pub trait Node: Any + Send + Sync {
    fn kind(&self) -> Kind;
    fn size(&self) -> u64 {
        0
    }
    /// When the contents last changed, in seconds since 1970; 0 if unknown
    fn modified(&self) -> u64 {
        0
    }
    /// Bytes in total and free in the file system that this belongs to
    fn space(&self) -> Result<(u64, u64), Errno> {
        Err(Errno::Denied)
    }
    fn read_at(&self, _at: u64, _buf: &mut [u8]) -> Result<usize, Errno> {
        Err(self.refusal())
    }
    fn write_at(&self, _at: u64, _data: &[u8]) -> Result<usize, Errno> {
        Err(self.refusal())
    }
    /// A pipe or device: has no positions, and reading returns what there is.
    fn is_stream(&self) -> bool {
        false
    }
    /// For polling: where to wait until `is_ready` may have changed.
    fn queue(&self) -> Option<&WaitQueue> {
        None
    }
    fn is_ready(&self) -> bool {
        true
    }
    /// Write everything without waiting, or nothing.
    fn try_write(&self, _data: &[u8]) -> Result<(), Errno> {
        Err(Errno::Denied)
    }
    fn truncate(&self) -> Result<(), Errno> {
        Err(self.refusal())
    }
    fn lookup(&self, _name: &str) -> Result<Arc<dyn Node>, Errno> {
        Err(Errno::NotDir)
    }
    fn entries(&self) -> Result<Vec<Entry>, Errno> {
        Err(Errno::NotDir)
    }
    fn create(&self, _name: &str, _kind: Kind) -> Result<Arc<dyn Node>, Errno> {
        Err(if self.kind() == Kind::Dir { Errno::Denied } else { Errno::NotDir })
    }
    fn unlink(&self, _name: &str) -> Result<(), Errno> {
        Err(if self.kind() == Kind::Dir { Errno::Denied } else { Errno::NotDir })
    }
    /// Move the entry `name` to the directory `dir`, as `new`. A file may
    /// replace a file. Callers go through `fs::rename`, which checks the rest.
    fn rename(&self, _name: &str, _dir: &dyn Node, _new: &str) -> Result<(), Errno> {
        Err(if self.kind() == Kind::Dir { Errno::Denied } else { Errno::NotDir })
    }
    #[doc(hidden)]
    fn refusal(&self) -> Errno {
        if self.kind() == Kind::Dir { Errno::IsDir } else { Errno::Denied }
    }
}

/// (path components, root of the mounted file system)
type Mount = (Vec<String>, Arc<dyn Node>);
static MOUNTS: SpinLock<Vec<Mount>> = SpinLock::new(Vec::new());

/// Split an absolute path, resolving `.` and `..` by name.
fn split(path: &str) -> Result<Vec<&str>, Errno> {
    if !path.starts_with('/') {
        return Err(Errno::Invalid);
    }
    let mut parts = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ if p.len() > NAME_MAX || p.contains('\0') => return Err(Errno::Invalid),
            _ => parts.push(p),
        }
    }
    Ok(parts)
}

pub fn mount(path: &str, root: Arc<dyn Node>) -> Result<(), Errno> {
    let parts = split(path)?;
    if !parts.is_empty() && walk(&parts)?.kind() != Kind::Dir {
        return Err(Errno::NotDir);
    }
    let parts: Vec<String> = parts.into_iter().map(Into::into).collect();
    let mut mounts = MOUNTS.lock();
    if mounts.iter().any(|m| m.0 == parts) {
        return Err(Errno::Busy);
    }
    mounts.push((parts, root));
    Ok(())
}

fn walk(parts: &[&str]) -> Result<Arc<dyn Node>, Errno> {
    // The mount with the longest matching prefix wins.
    let (depth, mut node) = MOUNTS
        .lock()
        .iter()
        .filter(|(at, _)| at.len() <= parts.len() && at.iter().zip(parts).all(|(a, b)| a == b))
        .max_by_key(|(at, _)| at.len())
        .map(|(at, root)| (at.len(), root.clone()))
        .ok_or(Errno::NotFound)?;
    for name in &parts[depth..] {
        node = node.lookup(name)?;
    }
    Ok(node)
}

pub fn resolve(path: &str) -> Result<Arc<dyn Node>, Errno> {
    walk(&split(path)?)
}
pub fn create(path: &str, kind: Kind) -> Result<Arc<dyn Node>, Errno> {
    let parts = split(path)?;
    let (name, dir) = parts.split_last().ok_or(Errno::Exists)?;
    walk(dir)?.create(name, kind)
}
pub fn unlink(path: &str) -> Result<(), Errno> {
    let parts = split(path)?;
    let (name, dir) = parts.split_last().ok_or(Errno::Busy)?;
    if MOUNTS.lock().iter().any(|m| m.0 == parts) {
        return Err(Errno::Busy);
    }
    walk(dir)?.unlink(name)
}
pub fn rename(from: &str, to: &str) -> Result<(), Errno> {
    // Two at once could move two directories into each other.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let (from, to) = (split(from)?, split(to)?);
    let (Some((name, dir)), Some((new, new_dir))) = (from.split_last(), to.split_last()) else {
        return Err(Errno::Busy);
    };
    if to.len() > from.len() && to.starts_with(&from) {
        return Err(Errno::Invalid); // into itself
    }
    let holds_mount = |p: &[&str]| MOUNTS.lock().iter().any(|m| m.0.len() >= p.len() && m.0.iter().zip(p).all(|(a, b)| a == b));
    if holds_mount(&from) || holds_mount(&to) {
        return Err(Errno::Busy);
    }
    let _guard = ONE_AT_A_TIME.lock();
    walk(dir)?.rename(name, &*walk(new_dir)?, new)
}

/// Copy the part of `data` starting at `at` into `buf`.
pub fn read_slice(data: &[u8], at: u64, buf: &mut [u8]) -> usize {
    let rest = data.get(at.min(data.len() as u64) as usize..).unwrap_or(&[]);
    let n = rest.len().min(buf.len());
    buf[..n].copy_from_slice(&rest[..n]);
    n
}
