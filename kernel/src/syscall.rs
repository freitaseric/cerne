//! System calls. Arguments come from untrusted code: pointers are only used
//! through `UserMemory`, which checks them against the caller's own mappings.
use crate::arch::{self, TrapFrame};
use crate::file::{Handle, OpenFile};
use crate::ipc::{self, Endpoint, Msg, ServerEnd};
use crate::mm::{shared::SharedMemory, PAGE};
use crate::sched::{self, Task};
use crate::sync::{self, WaitQueue};
use crate::{display, fs, pipe, process};
use abi::{
    DirEntry, Errno, Message, PollItem, Sys, DRIVER_FD, MAX_MESSAGE, MAX_POLL, NAME_MAX, NO_HANDLE, O_READ, O_WRITE, PATH_MAX,
};
use alloc::{string::String, sync::Arc, vec, vec::Vec};

const CHUNK: usize = 4096;

pub fn handle(frame: &mut TrapFrame) {
    arch::enable_interrupts();
    let result = match Sys::from_raw(frame.rax) {
        // Handled here so that nothing on this stack is left undropped.
        Some(Sys::Exit) => sched::exit(frame.rdi as i64),
        Some(call) => dispatch(call, [frame.rdi, frame.rsi, frame.rdx, frame.r10]),
        None => Err(Errno::NoSuchCall),
    };
    frame.rax = match result {
        Ok(v) => v,
        Err(e) => -(e as i64) as u64,
    };
}

fn dispatch(call: Sys, [a, b, c, d]: [u64; 4]) -> Result<u64, Errno> {
    let me = &*sched::current();
    match call {
        Sys::Exit => unreachable!(),
        Sys::Write => {
            let file = me.file(a)?;
            // Each piece that goes to a disk has to wait for it.
            let chunk = if file.node.is_stream() { CHUNK } else { cfs::MAX_WRITE };
            transfer(c, chunk, false, |at, buf| {
                me.with_memory(|m| m.copy_in(offset(b, at)?, buf))?;
                file.write(buf)
            })
        }
        Sys::Read => {
            let file = me.file(a)?;
            // More of a stream might take forever to arrive.
            transfer(c, CHUNK, file.node.is_stream(), |at, buf| {
                let n = file.read(buf)?;
                me.with_memory(|m| m.copy_out(offset(b, at)?, &buf[..n]))?;
                Ok(n)
            })
        }
        Sys::Open => me.add_handle(Handle::File(OpenFile::open(&path(me, a, b)?, c)?)),
        Sys::Close => me.close(a).map(|_| 0),
        Sys::Spawn => {
            let path = path(me, a, b)?;
            let args = bytes(me, c, d, CHUNK)?;
            // Children get the standard files, but never a server's role.
            let inherit = |h: &Option<Handle>| h.clone().filter(|h| matches!(h, Handle::File(_)));
            let files = me.files.lock().iter().take(3).map(inherit).collect();
            process::spawn(&path, &args, files)
        }
        Sys::Wait | Sys::TryWait => {
            // Check the pointer first: a collected exit code cannot be put back.
            me.with_memory(|m| m.copy_out(b, &[0; 8]))?;
            let (pid, code) = sched::collect((a != 0).then_some(a), matches!(call, Sys::Wait))?;
            me.with_memory(|m| m.copy_out(b, &code.to_le_bytes()))?;
            Ok(pid)
        }
        Sys::Yield => {
            sched::yield_now();
            Ok(0)
        }
        Sys::Sleep => {
            sched::sleep_ms(a);
            Ok(0)
        }
        Sys::GetPid => Ok(me.pid),
        Sys::GrowHeap => me.with_memory(|m| m.grow_heap(a)),
        Sys::Unlink => fs::unlink(&path(me, a, b)?).map(|_| 0),
        Sys::Mkdir => fs::create(&path(me, a, b)?, fs::Kind::Dir).map(|_| 0),
        Sys::ReadDir => {
            let Some(e) = me.file(a)?.next_entry()? else { return Ok(0) };
            let len = e.name.len().min(NAME_MAX);
            let mut out = DirEntry { size: e.size, is_dir: (e.kind == fs::Kind::Dir) as u8, name_len: len as u8, ..DirEntry::EMPTY };
            out.name[..len].copy_from_slice(&e.name.as_bytes()[..len]);
            // DirEntry has no implicit padding, so no kernel memory leaks out.
            let raw = unsafe { core::slice::from_raw_parts(&raw const out as *const u8, size_of::<DirEntry>()) };
            me.with_memory(|m| m.copy_out(b, raw))?;
            Ok(1)
        }
        Sys::Uptime => Ok(sched::uptime_ms()),
        Sys::LowerWeight => sched::lower_weight(a),
        Sys::Seek => me.file(a)?.seek(b).map(|_| 0),
        Sys::Kill => sched::kill(a).map(|_| 0),
        Sys::Listen => me.add_handle(Handle::Server(Arc::new(ipc::listen(path(me, a, b)?)?))),
        Sys::Connect => me.add_handle(Handle::Client(ipc::connect(&path(me, a, b)?)?)),
        Sys::Pipe => {
            me.with_memory(|m| m.copy_out(a, &[0; 16]))?;
            let (reader, writer) = pipe::new();
            let reader = me.add_handle(Handle::File(OpenFile::from_node(Arc::new(reader), O_READ)))?;
            let writer = me
                .add_handle(Handle::File(OpenFile::from_node(Arc::new(writer), O_WRITE)))
                .inspect_err(|_| {
                    let _ = me.close(reader);
                })?;
            me.with_memory(|m| m.copy_out(a, &reader.to_le_bytes()).and(m.copy_out(a + 8, &writer.to_le_bytes())))?;
            Ok(0)
        }
        Sys::TryWrite => me.file(a)?.try_write(&bytes(me, b, c, CHUNK)?).map(|_| 0),
        Sys::Poll => poll(me, a, b, c),
        Sys::CreateMemory => me.add_handle(Handle::Memory(SharedMemory::new(a)?)),
        Sys::MapMemory => {
            let Handle::Memory(memory) = me.handle(a)? else { return Err(Errno::BadFd) };
            if b > memory.pages() as u64 * PAGE {
                return Err(Errno::Invalid);
            }
            me.with_memory(|m| m.map_shared(memory))
        }
        Sys::UnmapMemory => me.with_memory(|m| m.unmap_shared(a)).map(|_| 0),
        Sys::Display => {
            me.with_memory(|m| m.copy_out(a, &[0; 16]))?;
            let memory = SharedMemory::display()?;
            let SharedMemory::Display(display::Framebuffer { info, .. }) = &*memory else { unreachable!() };
            let fields = [info.width, info.height, info.stride, 0];
            let raw: Vec<u8> = fields.into_iter().flat_map(u32::to_le_bytes).collect();
            me.with_memory(|m| m.copy_out(a, &raw))?;
            me.add_handle(Handle::Memory(memory))
        }
        Sys::Rename => fs::rename(&path(me, a, b)?, &path(me, c, d)?).map(|_| 0),
        Sys::FileInfo => {
            let node = fs::resolve(&path(me, a, b)?)?;
            let is_dir = (node.kind() == fs::Kind::Dir) as u64;
            // The fields of abi::FileInfo; the last one includes its padding.
            write_numbers(me, c, &[node.size(), node.modified(), is_dir])
        }
        Sys::DiskInfo => {
            let (total, free) = fs::resolve(&path(me, a, b)?)?.space()?;
            write_numbers(me, c, &[total, free])
        }
        Sys::PrepareDisk => crate::prepare_disk(&path(me, a, b)?).map(|_| 0),
        Sys::InstallDisk => crate::install::start(&path(me, a, b)?).map(|_| 0),
        Sys::Power => crate::power::request(&me.name, a).map(|_| 0),
        Sys::DmaAddress => {
            // Endpoints do not travel, so only a driver has one with a device.
            let Ok(Handle::Server(driver)) = me.handle(DRIVER_FD) else { return Err(Errno::Denied) };
            let device = driver.0.device.as_ref().ok_or(Errno::Denied)?;
            let Handle::Memory(memory) = me.handle(a)? else { return Err(Errno::BadFd) };
            device.dma_address(&memory, b)
        }
        Sys::Duplicate => me.set_handle(b, me.handle(a)?).map(|_| 0),
        Sys::Call => {
            let Handle::Client(endpoint) = me.handle(a)? else { return Err(Errno::BadFd) };
            exchange(me, &endpoint, b, c).map(|_| 0)
        }
        Sys::Receive => {
            let end = server(me, a)?;
            let head = message(me, b)?;
            let (token, msg) = end.0.receive(c, head.capacity.min(MAX_MESSAGE as u64) as usize)?;
            if let Err(e) = store(me, b, head, &msg) {
                // The server cannot answer what it never saw.
                let _ = end.0.reply(token, Err(Errno::PeerGone));
                return Err(e);
            }
            Ok(token)
        }
        Sys::Reply => {
            let msg = load(me, &message(me, c)?)?;
            server(me, a)?.0.reply(b, Ok(msg)).map(|_| 0)
        }
        Sys::WaitInterrupt => server(me, a)?.0.wait_interrupt(b),
    }
}

fn write_numbers(me: &Task, ptr: u64, numbers: &[u64]) -> Result<u64, Errno> {
    let raw: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    me.with_memory(|m| m.copy_out(ptr, &raw)).map(|_| 0)
}

fn server(me: &Task, fd: u64) -> Result<Arc<ServerEnd>, Errno> {
    match me.handle(fd)? {
        Handle::Server(s) => Ok(s),
        _ => Err(Errno::BadFd),
    }
}
fn message(me: &Task, ptr: u64) -> Result<Message, Errno> {
    let mut raw = [0; size_of::<Message>()];
    me.with_memory(|m| m.copy_in(ptr, &mut raw))?;
    // Any bytes make a valid Message: it consists of integers only.
    Ok(unsafe { (&raw const raw as *const Message).read_unaligned() })
}
fn load(me: &Task, head: &Message) -> Result<Msg, Errno> {
    let data = bytes(me, head.data, head.len, MAX_MESSAGE)?;
    let mut handles = Vec::new();
    for fd in head.handles.into_iter().filter(|&h| h != NO_HANDLE) {
        match me.handle(fd)? {
            // A device's registers stay with its driver, and end with it.
            Handle::Memory(m) if matches!(*m, SharedMemory::Device { .. }) => return Err(Errno::Denied),
            h @ (Handle::File(_) | Handle::Memory(_)) => handles.push(h),
            _ => return Err(Errno::Denied),
        }
    }
    Ok(Msg { op: head.op, attempt: head.attempt, args: head.args, data, handles, sender: 0 })
}
fn store(me: &Task, ptr: u64, mut head: Message, msg: &Msg) -> Result<(), Errno> {
    if msg.data.len() as u64 > head.capacity {
        return Err(Errno::TooBig);
    }
    me.with_memory(|m| m.copy_out(head.data, &msg.data))?;
    (head.op, head.attempt, head.args, head.len) = (msg.op, msg.attempt, msg.args, msg.data.len() as u64);
    head.sender = msg.sender;
    head.handles = [NO_HANDLE; 2];
    for (slot, h) in head.handles.iter_mut().zip(&msg.handles).take(head.accept.min(2) as usize) {
        *slot = me.add_handle(h.clone())?;
    }
    // Message has no implicit padding, so no kernel memory leaks out.
    let raw = unsafe { core::slice::from_raw_parts(&raw const head as *const u8, size_of::<Message>()) };
    me.with_memory(|m| m.copy_out(ptr, raw))
}
fn exchange(me: &Task, endpoint: &Endpoint, ptr: u64, timeout: u64) -> Result<(), Errno> {
    let head = message(me, ptr)?;
    let answer = endpoint.call(load(me, &head)?, timeout, true)?;
    store(me, ptr, head, &answer)
}

fn poll(me: &Task, ptr: u64, count: u64, timeout: u64) -> Result<u64, Errno> {
    let raw = bytes(me, ptr, count.saturating_mul(size_of::<PollItem>() as u64), MAX_POLL * size_of::<PollItem>())?;
    let fds = raw.chunks(size_of::<PollItem>()).map(|c| u64::from_le_bytes(c[..8].try_into().unwrap()));
    let handles = fds.map(|fd| me.handle(fd)).collect::<Result<Vec<_>, _>>()?;
    let queues: Vec<&WaitQueue> = handles.iter().filter_map(Handle::queue).collect();
    let ready = sync::wait_many(&queues, timeout, true, || handles.iter().any(Handle::is_ready).then_some(()));
    match ready {
        Ok(()) | Err(Errno::TimedOut) => {}
        Err(e) => return Err(e),
    }
    let mut n = 0;
    for (i, h) in handles.iter().enumerate() {
        let ready = h.is_ready() as u64;
        n += ready;
        me.with_memory(|m| m.copy_out(ptr + (i * size_of::<PollItem>()) as u64 + 8, &ready.to_le_bytes()))?;
    }
    Ok(n)
}

fn offset(ptr: u64, at: usize) -> Result<u64, Errno> {
    ptr.checked_add(at as u64).ok_or(Errno::Fault)
}

/// Move `len` bytes in chunks. Stops early on a short transfer; an error after
/// some progress reports the progress.
fn transfer(
    len: u64, chunk: usize, once: bool, mut step: impl FnMut(usize, &mut [u8]) -> Result<usize, Errno>,
) -> Result<u64, Errno> {
    let len = len.min(i64::MAX as u64) as usize;
    let mut buf = vec![0; len.min(chunk)];
    let mut done = 0;
    while done < len {
        let want = (len - done).min(chunk);
        match step(done, &mut buf[..want]) {
            Ok(n) => {
                done += n;
                if n < want || once {
                    break;
                }
            }
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(done as u64)
}

fn bytes(me: &Task, ptr: u64, len: u64, max: usize) -> Result<Vec<u8>, Errno> {
    if len > max as u64 {
        return Err(Errno::TooBig);
    }
    let mut buf = vec![0; len as usize];
    me.with_memory(|m| m.copy_in(ptr, &mut buf))?;
    Ok(buf)
}
fn path(me: &Task, ptr: u64, len: u64) -> Result<String, Errno> {
    String::from_utf8(bytes(me, ptr, len, PATH_MAX)?).map_err(|_| Errno::Invalid)
}
