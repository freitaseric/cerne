//! Open files: what a process's file descriptors refer to.
use crate::fs::{self, Kind, Node};
use crate::ipc::{Endpoint, ServerEnd};
use crate::sched::{limits, Task};
use crate::sync::SpinLock;
use abi::{Errno, O_CREATE, O_READ, O_TRUNC, O_WRITE};
use alloc::sync::Arc;

/// What a descriptor refers to.
#[derive(Clone)]
pub enum Handle {
    File(Arc<OpenFile>),
    Server(Arc<ServerEnd>),
    Client(Arc<Endpoint>),
}

pub struct OpenFile {
    pub node: Arc<dyn Node>,
    flags: u64,
    position: SpinLock<u64>,
}

impl OpenFile {
    pub fn open(path: &str, flags: u64) -> Result<Arc<Self>, Errno> {
        if flags & !(O_READ | O_WRITE | O_CREATE | O_TRUNC) != 0 || flags & (O_READ | O_WRITE) == 0 {
            return Err(Errno::Invalid);
        }
        let node = match fs::resolve(path) {
            Err(Errno::NotFound) if flags & O_CREATE != 0 => fs::create(path, Kind::File)?,
            other => other?,
        };
        if flags & O_WRITE != 0 {
            if node.kind() == Kind::Dir {
                return Err(Errno::IsDir);
            }
            if flags & O_TRUNC != 0 {
                node.truncate()?;
            }
        }
        Ok(Arc::new(Self { node, flags, position: SpinLock::new(0) }))
    }

    // Two processes using one OpenFile at once may both start from the same
    // position; each individual read or write is still consistent.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize, Errno> {
        if self.flags & O_READ == 0 {
            return Err(Errno::Denied);
        }
        let at = *self.position.lock();
        let n = self.node.read_at(at, buf)?;
        *self.position.lock() = at + n as u64;
        Ok(n)
    }
    pub fn write(&self, data: &[u8]) -> Result<usize, Errno> {
        if self.flags & O_WRITE == 0 {
            return Err(Errno::Denied);
        }
        let at = *self.position.lock();
        let n = self.node.write_at(at, data)?;
        *self.position.lock() = at + n as u64;
        Ok(n)
    }
    pub fn seek(&self, to: u64) -> Result<(), Errno> {
        if to > i64::MAX as u64 {
            return Err(Errno::Invalid);
        }
        *self.position.lock() = to;
        Ok(())
    }
    /// Directories use the position as an index into their entries.
    pub fn next_entry(&self) -> Result<Option<fs::Entry>, Errno> {
        let at = *self.position.lock();
        let entry = self.node.entries()?.into_iter().nth(at as usize);
        if entry.is_some() {
            *self.position.lock() = at + 1;
        }
        Ok(entry)
    }
}

impl Task {
    pub fn add_handle(&self, handle: Handle) -> Result<u64, Errno> {
        let mut files = self.files.lock();
        let fd = match files.iter().position(Option::is_none) {
            Some(free) => free,
            None if files.len() < limits::FILES => {
                files.push(None);
                files.len() - 1
            }
            None => {
                drop(files);
                return Err(Errno::Quota);
            }
        };
        files[fd] = Some(handle);
        Ok(fd as u64)
    }
    pub fn file(&self, fd: u64) -> Result<Arc<OpenFile>, Errno> {
        match self.handle(fd)? {
            Handle::File(f) => Ok(f),
            _ => Err(Errno::BadFd),
        }
    }
    pub fn handle(&self, fd: u64) -> Result<Handle, Errno> {
        self.files.lock().get(fd as usize).cloned().flatten().ok_or(Errno::BadFd)
    }
    pub fn close(&self, fd: u64) -> Result<(), Errno> {
        // The statement ends, and the lock with it, before the file is dropped.
        let file = self.files.lock().get_mut(fd as usize).and_then(Option::take);
        file.map(drop).ok_or(Errno::BadFd)
    }
}
