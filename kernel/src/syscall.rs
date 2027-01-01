//! System calls. Arguments come from untrusted code: pointers are only used
//! through `UserMemory`, which checks them against the caller's own mappings.
use crate::arch::{self, TrapFrame};
use crate::file::OpenFile;
use crate::sched::{self, Task};
use crate::{fs, process};
use abi::{DirEntry, Errno, Sys, NAME_MAX, PATH_MAX};
use alloc::{string::String, vec, vec::Vec};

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
            transfer(c, |at, buf| {
                me.with_memory(|m| m.copy_in(offset(b, at)?, buf))?;
                file.write(buf)
            })
        }
        Sys::Read => {
            let file = me.file(a)?;
            transfer(c, |at, buf| {
                let n = file.read(buf)?;
                me.with_memory(|m| m.copy_out(offset(b, at)?, &buf[..n]))?;
                Ok(n)
            })
        }
        Sys::Open => me.add_file(OpenFile::open(&path(me, a, b)?, c)?),
        Sys::Close => me.close(a).map(|_| 0),
        Sys::Spawn => {
            let path = path(me, a, b)?;
            let args = bytes(me, c, d, CHUNK)?;
            let files = me.files.lock().iter().take(3).cloned().collect();
            process::spawn(&path, &args, files)
        }
        Sys::Wait => {
            // Check the pointer first: a collected exit code cannot be put back.
            me.with_memory(|m| m.copy_out(b, &[0; 8]))?;
            let (pid, code) = sched::wait((a != 0).then_some(a))?;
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
    }
}

fn offset(ptr: u64, at: usize) -> Result<u64, Errno> {
    ptr.checked_add(at as u64).ok_or(Errno::Fault)
}

/// Move `len` bytes in chunks. Stops early on a short transfer; an error after
/// some progress reports the progress.
fn transfer(len: u64, mut step: impl FnMut(usize, &mut [u8]) -> Result<usize, Errno>) -> Result<u64, Errno> {
    let len = len.min(i64::MAX as u64) as usize;
    let mut buf = vec![0; len.min(CHUNK)];
    let mut done = 0;
    while done < len {
        let want = (len - done).min(CHUNK);
        match step(done, &mut buf[..want]) {
            Ok(n) => {
                done += n;
                if n < want {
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
