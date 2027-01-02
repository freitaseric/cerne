//! /dev/input: what all keyboards and mice do, in one stream. Their drivers write
//! events into a pipe, each whole or not at all, so they cannot get mixed up.
use super::{CharDevice, Device, Probe};
use crate::file::{Handle, OpenFile};
use crate::fs::Node;
use crate::pipe;
use crate::sync::{SpinLock, WaitQueue};
use abi::{Errno, O_WRITE};
use alloc::sync::Arc;

struct Input(pipe::Reader);
impl CharDevice for Input {
    fn read(&self, buf: &mut [u8]) -> Result<usize, Errno> {
        self.0.read_at(0, buf)
    }
    fn write(&self, _: &[u8]) -> Result<usize, Errno> {
        Err(Errno::Denied)
    }
    fn queue(&self) -> Option<&WaitQueue> {
        self.0.queue()
    }
    fn is_ready(&self) -> bool {
        self.0.is_ready()
    }
}

static EVENTS: SpinLock<Option<Handle>> = SpinLock::new(None);

pub fn add(ctx: &mut Probe) {
    let (reader, writer) = pipe::new();
    *EVENTS.lock() = Some(Handle::File(OpenFile::from_node(Arc::new(writer), O_WRITE)));
    ctx.add_device("input", Device::Char(Arc::new(Input(reader))));
}
/// What an input driver gets as DRIVER_EVENTS_FD
pub fn events() -> Result<Handle, Errno> {
    EVENTS.lock().clone().ok_or(Errno::NotFound)
}
