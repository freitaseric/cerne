//! Files in memory. Holds the root directory and the boot programs.
use super::{Entry, Kind, Node};
use crate::sync::Mutex;
use abi::Errno;
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec::Vec};
use core::any::Any;
use core::sync::atomic::{AtomicUsize, Ordering::*};

const MAX_FILE: usize = 8 << 20;

/// Bytes in use across all files, and the most there may be, so that files
/// cannot starve the kernel of memory.
static USED: AtomicUsize = AtomicUsize::new(0);
static BUDGET: AtomicUsize = AtomicUsize::new(0);

pub fn set_budget(bytes: usize) {
    BUDGET.store(bytes, Relaxed);
}

fn space() -> Result<(u64, u64), Errno> {
    let (total, used) = (BUDGET.load(Relaxed), USED.load(Relaxed));
    Ok((total as u64, total.saturating_sub(used) as u64))
}

struct RamFile(Mutex<Vec<u8>>);
struct RamDir(Mutex<BTreeMap<String, Arc<dyn Node>>>);

pub fn new() -> Arc<dyn Node> {
    Arc::new(RamDir(Mutex::new(BTreeMap::new())))
}

fn grow(data: &mut Vec<u8>, to: usize) -> Result<(), Errno> {
    let old = data.capacity();
    if to > old {
        // Doubling keeps appends cheap; charge for real capacity.
        let capacity = to.next_power_of_two().min(MAX_FILE);
        let extra = capacity - old;
        if USED.fetch_add(extra, Relaxed) + extra > BUDGET.load(Relaxed)
            || data.try_reserve_exact(capacity - data.len()).is_err()
        {
            USED.fetch_sub(extra, Relaxed);
            return Err(Errno::NoSpace);
        }
        // The allocation may be larger than requested; keep the books exact.
        USED.fetch_add(data.capacity() - capacity, Relaxed);
    }
    data.resize(to, 0);
    Ok(())
}

impl Drop for RamFile {
    fn drop(&mut self) {
        USED.fetch_sub(self.0.lock().capacity(), Relaxed);
    }
}

impl Node for RamFile {
    fn kind(&self) -> Kind {
        Kind::File
    }
    fn size(&self) -> u64 {
        self.0.lock().len() as u64
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        Ok(super::read_slice(&self.0.lock(), at, buf))
    }
    fn space(&self) -> Result<(u64, u64), Errno> {
        space()
    }
    fn write_at(&self, at: u64, new: &[u8]) -> Result<usize, Errno> {
        let end = at.checked_add(new.len() as u64).filter(|&e| e <= MAX_FILE as u64).ok_or(Errno::TooBig)? as usize;
        let mut data = self.0.lock();
        if end > data.len() {
            grow(&mut data, end)?;
        }
        data[at as usize..end].copy_from_slice(new);
        Ok(new.len())
    }
    fn truncate(&self) -> Result<(), Errno> {
        let old = core::mem::take(&mut *self.0.lock());
        USED.fetch_sub(old.capacity(), Relaxed);
        Ok(())
    }
}

impl Node for RamDir {
    fn kind(&self) -> Kind {
        Kind::Dir
    }
    fn space(&self) -> Result<(u64, u64), Errno> {
        space()
    }
    fn lookup(&self, name: &str) -> Result<Arc<dyn Node>, Errno> {
        self.0.lock().get(name).cloned().ok_or(Errno::NotFound)
    }
    fn entries(&self) -> Result<Vec<Entry>, Errno> {
        let entry = |(name, n): (&String, &Arc<dyn Node>)| Entry { name: name.clone(), kind: n.kind(), size: n.size() };
        Ok(self.0.lock().iter().map(entry).collect())
    }
    fn create(&self, name: &str, kind: Kind) -> Result<Arc<dyn Node>, Errno> {
        // Names cost memory as well.
        if USED.load(Relaxed) >= BUDGET.load(Relaxed) {
            return Err(Errno::NoSpace);
        }
        let mut children = self.0.lock();
        if children.contains_key(name) {
            return Err(Errno::Exists);
        }
        let node: Arc<dyn Node> = match kind {
            Kind::Dir => new(),
            Kind::File => Arc::new(RamFile(Mutex::new(Vec::new()))),
        };
        children.insert(name.into(), node.clone());
        Ok(node)
    }
    fn unlink(&self, name: &str) -> Result<(), Errno> {
        let mut children = self.0.lock();
        let node = children.get(name).ok_or(Errno::NotFound)?;
        if node.kind() == Kind::Dir && !node.entries()?.is_empty() {
            return Err(Errno::NotEmpty);
        }
        // Open files stay readable until the last descriptor closes.
        children.remove(name);
        Ok(())
    }
    fn rename(&self, name: &str, dir: &dyn Node, new: &str) -> Result<(), Errno> {
        let dir = (dir as &dyn Any).downcast_ref::<Self>().ok_or(Errno::OtherFileSystem)?;
        let node = self.lookup(name)?;
        // One directory at a time, as two could deadlock. In between, the node
        // has both names.
        {
            let mut children = dir.0.lock();
            match children.get(new) {
                Some(old) if Arc::ptr_eq(old, &node) => return Ok(()),
                Some(old) if old.kind() == Kind::Dir || node.kind() == Kind::Dir => return Err(Errno::Exists),
                _ => {}
            }
            children.insert(new.into(), node);
        }
        self.0.lock().remove(name);
        Ok(())
    }
}
