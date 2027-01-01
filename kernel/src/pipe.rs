//! Pipes: a small buffer between a writing and a reading end.
use crate::fs::{Kind, Node};
use crate::sync::{SpinLock, WaitQueue};
use abi::{Errno, FOREVER};
use alloc::{collections::VecDeque, sync::Arc};

const CAPACITY: usize = 8192;

struct State {
    data: VecDeque<u8>,
    reader: bool,
    writer: bool,
}
struct Pipe {
    state: SpinLock<State>,
    changed: WaitQueue,
}
pub struct Reader(Arc<Pipe>);
pub struct Writer(Arc<Pipe>);

pub fn new() -> (Reader, Writer) {
    let state = State { data: VecDeque::with_capacity(CAPACITY), reader: true, writer: true };
    let pipe = Arc::new(Pipe { state: SpinLock::new(state), changed: WaitQueue::new() });
    (Reader(pipe.clone()), Writer(pipe))
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.state.lock().reader = false;
        self.0.changed.wake_all();
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.0.state.lock().writer = false;
        self.0.changed.wake_all();
    }
}

impl Node for Reader {
    fn kind(&self) -> Kind {
        Kind::File
    }
    fn is_stream(&self) -> bool {
        true
    }
    fn queue(&self) -> Option<&WaitQueue> {
        Some(&self.0.changed)
    }
    fn is_ready(&self) -> bool {
        let s = self.0.state.lock();
        !s.data.is_empty() || !s.writer
    }
    /// 0 means that the writing end is gone and everything has been read.
    fn read_at(&self, _: u64, buf: &mut [u8]) -> Result<usize, Errno> {
        let n = self.0.changed.wait_limited(FOREVER, true, || {
            let mut s = self.0.state.lock();
            if s.data.is_empty() && s.writer && !buf.is_empty() {
                return None;
            }
            let n = s.data.len().min(buf.len());
            s.data.drain(..n).zip(buf.iter_mut()).for_each(|(b, out)| *out = b);
            Some(n)
        })?;
        self.0.changed.wake_all();
        Ok(n)
    }
}

impl Writer {
    fn push(&self, data: &[u8], all: bool) -> Option<Result<usize, Errno>> {
        let mut s = self.0.state.lock();
        if !s.reader {
            return Some(Err(Errno::PeerGone));
        }
        let n = (CAPACITY - s.data.len()).min(data.len());
        if n < data.len() && (all || n == 0) {
            return None;
        }
        s.data.extend(&data[..n]);
        Some(Ok(n))
    }
}
impl Node for Writer {
    fn kind(&self) -> Kind {
        Kind::File
    }
    fn is_stream(&self) -> bool {
        true
    }
    fn queue(&self) -> Option<&WaitQueue> {
        Some(&self.0.changed)
    }
    /// For a writing end, polling reports that the reader is gone.
    fn is_ready(&self) -> bool {
        !self.0.state.lock().reader
    }
    fn write_at(&self, _: u64, data: &[u8]) -> Result<usize, Errno> {
        let n = self.0.changed.wait_limited(FOREVER, true, || self.push(data, false))??;
        self.0.changed.wake_all();
        Ok(n)
    }
    fn try_write(&self, data: &[u8]) -> Result<(), Errno> {
        self.push(data, true).unwrap_or(Err(Errno::Full))?;
        self.0.changed.wake_all();
        Ok(())
    }
}
