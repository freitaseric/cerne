//! Loading ELF programs and starting them in user mode.
use crate::arch::{self, TrapFrame};
use crate::file::Handle;
use crate::fs;
use crate::mm::user::{UserMemory, STACK_TOP};
use crate::sched::{self, limits, Pid};
use abi::Errno;
use alloc::{boxed::Box, vec::Vec};
use core::ops::Range;

const MAX_PROGRAM: u64 = 8 << 20;

fn field<const N: usize>(image: &[u8], at: usize) -> Result<[u8; N], Errno> {
    let end = at.checked_add(N).ok_or(Errno::NotExecutable)?;
    Ok(image.get(at..end).ok_or(Errno::NotExecutable)?.try_into().unwrap())
}
fn u16_at(i: &[u8], at: usize) -> Result<u16, Errno> {
    Ok(u16::from_le_bytes(field(i, at)?))
}
fn u32_at(i: &[u8], at: usize) -> Result<u32, Errno> {
    Ok(u32::from_le_bytes(field(i, at)?))
}
fn u64_at(i: &[u8], at: usize) -> Result<u64, Errno> {
    Ok(u64::from_le_bytes(field(i, at)?))
}

/// Load a statically linked x86_64 ELF file; returns its entry point.
/// `image` is untrusted, so every offset is checked.
fn load_elf(image: &[u8], memory: &mut UserMemory) -> Result<u64, Errno> {
    const LOAD: u32 = 1;
    let bad = Errno::NotExecutable;
    // 64-bit, little-endian, ELF version 1; type EXEC; machine x86_64
    if field::<7>(image, 0)? != *b"\x7fELF\x02\x01\x01" || u16_at(image, 16)? != 2 || u16_at(image, 18)? != 62 {
        return Err(bad);
    }
    let entry = u64_at(image, 24)?;
    let table = usize::try_from(u64_at(image, 32)?).map_err(|_| bad)?;
    if u16_at(image, 54)? != 56 {
        return Err(bad);
    }
    for i in 0..u16_at(image, 56)? as usize {
        let h = table.checked_add(i * 56).filter(|&h| h < image.len()).ok_or(bad)?;
        if u32_at(image, h)? != LOAD {
            continue;
        }
        let flags = u32_at(image, h + 4)?;
        let (offset, va) = (u64_at(image, h + 8)?, u64_at(image, h + 16)?);
        let (in_file, in_memory) = (u64_at(image, h + 32)?, u64_at(image, h + 40)?);
        if in_memory == 0 {
            continue;
        }
        let end = offset.checked_add(in_file).ok_or(bad)?;
        if in_file > in_memory || end > image.len() as u64 {
            return Err(bad);
        }
        memory.add_segment(va, in_memory, flags & 2 != 0, flags & 1 != 0)?;
        memory.load(va, &image[offset as usize..end as usize])?;
    }
    Ok(entry)
}

extern "C" fn start_user(frame: u64) -> ! {
    let frame = *unsafe { Box::from_raw(frame as *mut TrapFrame) };
    arch::disable_interrupts();
    unsafe { arch::enter_user(&frame) }
}

/// Start `path` as a child of the current task.
pub fn spawn(path: &str, args: &[u8], files: Vec<Option<Handle>>) -> Result<Pid, Errno> {
    let image = read_image(path)?;
    spawn_image(path.rsplit('/').next().unwrap_or(path), &image, args, files, Vec::new())
}

pub fn read_image(path: &str) -> Result<Vec<u8>, Errno> {
    let node = fs::resolve(path)?;
    if node.kind() == fs::Kind::Dir {
        return Err(Errno::IsDir);
    }
    let size = node.size();
    if size > MAX_PROGRAM {
        return Err(Errno::TooBig);
    }
    let mut image = Vec::new();
    image.try_reserve_exact(size as usize).map_err(|_| Errno::NoMemory)?;
    image.resize(size as usize, 0);
    let mut done = 0;
    while done < image.len() {
        match node.read_at(done as u64, &mut image[done..])? {
            0 => return Err(Errno::Io), // shrank while we were reading
            n => done += n,
        }
    }

    Ok(image)
}

/// The program receives a pointer to `args` and its length as its two
/// parameters. `ports` are I/O ports it may use directly.
pub fn spawn_image(
    name: &str, image: &[u8], args: &[u8], files: Vec<Option<Handle>>, ports: Vec<Range<u16>>,
) -> Result<Pid, Errno> {
    let mut memory = UserMemory::new(limits::PAGES)?;
    let entry = load_elf(image, &mut memory)?;
    let args_at = STACK_TOP - args.len() as u64;
    memory.copy_out(args_at, args)?;
    // The ABI expects the stack as it is right after a call instruction.
    let rsp = (args_at & !15) - 8;

    let frame = Box::into_raw(Box::new(TrapFrame::user(entry, rsp, (args_at, args.len() as u64))));
    sched::spawn(name, start_user, frame as u64, Some(memory), files, ports)
        .inspect_err(|_| drop(unsafe { Box::from_raw(frame) }))
}
