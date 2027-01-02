//! The user-space side of the system-call interface.
#![no_std]

extern crate alloc;

pub mod audio;
pub mod cd;
pub mod driver;
mod heap;
pub mod network;
pub mod ui;

pub use abi::*;
use core::arch::asm;
use alloc::{string::String, vec::Vec};
use core::fmt;

pub type Result<T> = core::result::Result<T, Errno>;

pub fn syscall(call: Sys, args: [u64; 4]) -> Result<u64> {
    let r: i64;
    unsafe {
        asm!("int 0x80", inlateout("rax") call as u64 => r,
             in("rdi") args[0], in("rsi") args[1], in("rdx") args[2], in("r10") args[3], options(nostack));
    }
    if r < 0 { Err(Errno::from_raw(-r).unwrap_or(Errno::Invalid)) } else { Ok(r as u64) }
}

pub fn exit(code: i64) -> ! {
    let _ = syscall(Sys::Exit, [code as u64, 0, 0, 0]);
    unreachable!()
}
pub fn write(fd: u64, data: &[u8]) -> Result<usize> {
    syscall(Sys::Write, [fd, data.as_ptr() as u64, data.len() as u64, 0]).map(|n| n as usize)
}
pub fn write_all(fd: u64, mut data: &[u8]) -> Result<()> {
    while !data.is_empty() {
        match write(fd, data)? {
            0 => return Err(Errno::Io),
            n => data = &data[n..],
        }
    }
    Ok(())
}
pub fn read(fd: u64, buf: &mut [u8]) -> Result<usize> {
    syscall(Sys::Read, [fd, buf.as_mut_ptr() as u64, buf.len() as u64, 0]).map(|n| n as usize)
}
pub fn open(path: &str, flags: u64) -> Result<u64> {
    syscall(Sys::Open, [path.as_ptr() as u64, path.len() as u64, flags, 0])
}
pub fn close(fd: u64) -> Result<()> {
    syscall(Sys::Close, [fd, 0, 0, 0]).map(drop)
}
pub fn seek(fd: u64, to: u64) -> Result<()> {
    syscall(Sys::Seek, [fd, to, 0, 0]).map(drop)
}
pub fn spawn(path: &str, args: &str) -> Result<u64> {
    syscall(Sys::Spawn, [path.as_ptr() as u64, path.len() as u64, args.as_ptr() as u64, args.len() as u64])
}
/// Wait for child `pid`, or any child if it is 0. Returns (pid, exit code).
pub fn wait(pid: u64) -> Result<(u64, i64)> {
    let mut code = 0i64;
    let pid = syscall(Sys::Wait, [pid, &raw mut code as u64, 0, 0])?;
    Ok((pid, code))
}
pub fn yield_now() {
    let _ = syscall(Sys::Yield, [0; 4]);
}
pub fn sleep_ms(ms: u64) {
    let _ = syscall(Sys::Sleep, [ms, 0, 0, 0]);
}
pub fn pid() -> u64 {
    syscall(Sys::GetPid, [0; 4]).unwrap_or(0)
}
pub fn uptime_ms() -> u64 {
    syscall(Sys::Uptime, [0; 4]).unwrap_or(0)
}
pub fn grow_heap(bytes: u64) -> Result<*mut u8> {
    syscall(Sys::GrowHeap, [bytes, 0, 0, 0]).map(|p| p as *mut u8)
}
pub fn unlink(path: &str) -> Result<()> {
    syscall(Sys::Unlink, [path.as_ptr() as u64, path.len() as u64, 0, 0]).map(drop)
}
pub fn mkdir(path: &str) -> Result<()> {
    syscall(Sys::Mkdir, [path.as_ptr() as u64, path.len() as u64, 0, 0]).map(drop)
}
/// Move a file or directory within a file system. Replaces a file at `to`, and
/// even a power cut leaves either the old one or the new one there.
pub fn rename(from: &str, to: &str) -> Result<()> {
    syscall(Sys::Rename, [from.as_ptr() as u64, from.len() as u64, to.as_ptr() as u64, to.len() as u64]).map(drop)
}
pub fn file_info(path: &str) -> Result<FileInfo> {
    let mut info = FileInfo::default();
    syscall(Sys::FileInfo, [path.as_ptr() as u64, path.len() as u64, &raw mut info as u64, 0])?;
    Ok(info)
}
/// Total and free bytes of the file system that holds `path`
pub fn disk_info(path: &str) -> Result<DiskInfo> {
    let mut info = DiskInfo::default();
    syscall(Sys::DiskInfo, [path.as_ptr() as u64, path.len() as u64, &raw mut info as u64, 0])?;
    Ok(info)
}
pub fn read_dir(fd: u64) -> Result<Option<DirEntry>> {
    let mut e = DirEntry::EMPTY;
    let n = syscall(Sys::ReadDir, [fd, &raw mut e as u64, 0, 0])?;
    Ok((n == 1).then_some(e))
}
pub fn lower_weight(weight: u64) -> Result<u64> {
    syscall(Sys::LowerWeight, [weight, 0, 0, 0])
}

pub fn kill(pid: u64) -> Result<()> {
    syscall(Sys::Kill, [pid, 0, 0, 0]).map(drop)
}
pub fn listen(name: &str) -> Result<u64> {
    syscall(Sys::Listen, [name.as_ptr() as u64, name.len() as u64, 0, 0])
}
pub fn connect(name: &str) -> Result<u64> {
    syscall(Sys::Connect, [name.as_ptr() as u64, name.len() as u64, 0, 0])
}
/// A message that sends the first `len` bytes of `buf` and receives into `buf`.
pub fn message(op: u32, args: [u64; 3], buf: &mut [u8], len: usize) -> Message {
    assert!(len <= buf.len());
    Message { op, attempt: 0, args, data: buf.as_mut_ptr() as u64, len: len as u64, capacity: buf.len() as u64, handles: [NO_HANDLE; 2], accept: 0, sender: 0 }
}
pub fn call(fd: u64, m: &mut Message, timeout_ms: u64) -> Result<()> {
    syscall(Sys::Call, [fd, m as *mut _ as u64, timeout_ms, 0]).map(drop)
}
pub fn receive(fd: u64, m: &mut Message, timeout_ms: u64) -> Result<u64> {
    syscall(Sys::Receive, [fd, m as *mut _ as u64, timeout_ms, 0])
}
pub fn reply(fd: u64, token: u64, m: &Message) -> Result<()> {
    syscall(Sys::Reply, [fd, token, m as *const _ as u64, 0]).map(drop)
}
pub fn wait_interrupt(fd: u64, timeout_ms: u64) -> Result<u64> {
    syscall(Sys::WaitInterrupt, [fd, timeout_ms, 0, 0])
}

/// (reading end, writing end)
pub fn pipe() -> Result<(u64, u64)> {
    let mut fds = [0u64; 2];
    syscall(Sys::Pipe, [&raw mut fds as u64, 0, 0, 0])?;
    Ok((fds[0], fds[1]))
}
pub fn try_write(fd: u64, data: &[u8]) -> Result<()> {
    syscall(Sys::TryWrite, [fd, data.as_ptr() as u64, data.len() as u64, 0]).map(drop)
}
/// Wait until something is ready; returns how many are.
pub fn poll(items: &mut [PollItem], timeout_ms: u64) -> Result<u64> {
    syscall(Sys::Poll, [items.as_mut_ptr() as u64, items.len() as u64, timeout_ms, 0])
}
pub fn create_memory(size: u64) -> Result<u64> {
    syscall(Sys::CreateMemory, [size, 0, 0, 0])
}
pub fn map_memory(fd: u64, size: u64) -> Result<*mut u8> {
    syscall(Sys::MapMemory, [fd, size, 0, 0]).map(|p| p as *mut u8)
}
/// # Safety
/// Nothing may refer to this memory any more.
pub unsafe fn unmap_memory(p: *mut u8) -> Result<()> {
    syscall(Sys::UnmapMemory, [p as u64, 0, 0, 0]).map(drop)
}
/// Physical address of a page of memory, for drivers.
pub fn dma_address(fd: u64, page: u64) -> Result<u64> {
    syscall(Sys::DmaAddress, [fd, page, 0, 0])
}
pub fn display() -> Result<(DisplayInfo, u64)> {
    let mut info = DisplayInfo::default();
    let fd = syscall(Sys::Display, [&raw mut info as u64, 0, 0, 0])?;
    Ok((info, fd))
}
pub fn duplicate(fd: u64, target: u64) -> Result<()> {
    syscall(Sys::Duplicate, [fd, target, 0, 0]).map(drop)
}
pub fn prepare_disk(name: &str) -> Result<()> {
    syscall(Sys::PrepareDisk, [name.as_ptr() as u64, name.len() as u64, 0, 0]).map(drop)
}
/// Erase a disk and install the system on it. See `Sys::InstallDisk`.
pub fn install_disk(name: &str) -> Result<()> {
    syscall(Sys::InstallDisk, [name.as_ptr() as u64, name.len() as u64, 0, 0]).map(drop)
}
/// Turn the computer off or restart it. See `Sys::Power`.
pub fn power(how: Power) -> Result<()> {
    syscall(Sys::Power, [how as u64, 0, 0, 0]).map(drop)
}
/// Collect children that have finished, without waiting.
pub fn reap() {
    let mut code = 0i64;
    while syscall(Sys::TryWait, [0, &raw mut code as u64, 0, 0]).is_ok() {}
}

/// A whole file, unless it is larger than `limit`.
pub fn read_file(path: &str, limit: usize) -> Result<Vec<u8>> {
    let fd = open(path, O_READ)?;
    let mut data = Vec::new();
    let mut buf = [0; 4096];
    let result = loop {
        match read(fd, &mut buf) {
            Ok(0) => break Ok(data),
            Ok(n) if data.len() + n > limit => break Err(Errno::TooBig),
            Ok(n) => data.extend_from_slice(&buf[..n]),
            Err(e) => break Err(e),
        }
    };
    close(fd)?;
    result
}
/// Read a small device or system file as text.
pub fn read_text(path: &str) -> Result<String> {
    // One read: /dev/clock never ends.
    let fd = open(path, O_READ)?;
    let mut buf = alloc::vec![0; 32 << 10];
    let n = read(fd, &mut buf);
    close(fd)?;
    buf.truncate(n?);
    String::from_utf8(buf).map_err(|_| Errno::Invalid)
}
pub fn write_file(path: &str, data: &[u8]) -> Result<()> {
    let fd = open(path, O_WRITE | O_CREATE | O_TRUNC)?;
    let result = write_all(fd, data);
    close(fd)?;
    result
}
/// The package on the disc in the CD drive, or why there is none.
pub fn read_disc_package() -> core::result::Result<Vec<u8>, String> {
    let fd = open("/dev/cdrom", O_READ).map_err(|_| String::from("This computer has no CD drive."))?;
    let read_at = |at: u64, mut buf: &mut [u8]| -> Result<()> {
        seek(fd, at)?;
        while !buf.is_empty() {
            match read(fd, buf)? {
                0 => return Err(Errno::Io), // past the end
                n => buf = &mut buf[n..],
            }
        }
        Ok(())
    };
    let data = package::iso::read_package(read_at, package::MAX_PACKAGE);
    let _ = close(fd);
    match data {
        Ok(Some(data)) => Ok(data),
        Ok(None) => Err("This disc does not contain an application for Cerne.".into()),
        Err(e) => Err(alloc::format!("The disc cannot be read: {e:?}")),
    }
}
/// Size of the disc in the CD drive in bytes, 0 if there is none
pub fn disc_size() -> u64 {
    list_dir("/dev").unwrap_or_default().into_iter().find(|d| d.0 == "cdrom").map_or(0, |d| d.2)
}
/// (name, is a directory, size), directories first
pub fn list_dir(path: &str) -> Result<Vec<(String, bool, u64)>> {
    let fd = open(path, O_READ)?;
    let mut all = Vec::new();
    let result = loop {
        match read_dir(fd) {
            Ok(Some(e)) => {
                let name = String::from_utf8_lossy(&e.name[..e.name_len as usize]).into_owned();
                all.push((name, e.is_dir != 0, e.size));
            }
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    close(fd)?;
    result?;
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(all)
}

/// Direct access to I/O ports. The CPU ends the process if the kernel has not
/// granted it the port.
pub mod io {
    use core::arch::asm;
    pub fn inb(port: u16) -> u8 {
        let v;
        unsafe { asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags)) };
        v
    }
    pub fn outb(port: u16, v: u8) {
        unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags)) }
    }
    /// Fill `buf`, of even length, with 16-bit reads.
    pub fn read_words(port: u16, buf: &mut [u8]) {
        unsafe {
            asm!("rep insw", in("dx") port, inout("rdi") buf.as_mut_ptr() => _,
                 inout("rcx") buf.len() / 2 => _, options(nostack, preserves_flags))
        }
    }
    pub fn write_words(port: u16, data: &[u8]) {
        unsafe {
            asm!("rep outsw", in("dx") port, inout("rsi") data.as_ptr() => _,
                 inout("rcx") data.len() / 2 => _, options(nostack, preserves_flags))
        }
    }
}

pub struct Stdout;
impl fmt::Write for Stdout {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_all(1, s.as_bytes()).map_err(|_| fmt::Error)
    }
}
#[macro_export]
macro_rules! print {
    ($($t:tt)*) => {{ use core::fmt::Write; let _ = write!($crate::Stdout, $($t)*); }};
}
#[macro_export]
macro_rules! println {
    ($($t:tt)*) => {{ use core::fmt::Write; let _ = writeln!($crate::Stdout, $($t)*); }};
}

/// Define the program's entry point: `entry!(main)` with `fn main(args: &str) -> i64`.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[no_mangle]
        extern "C" fn _start(args: *const u8, len: usize) -> ! {
            let args = unsafe { core::slice::from_raw_parts(args, len) };
            $crate::exit($main(core::str::from_utf8(args).unwrap_or("")))
        }
    };
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("{info}");
    exit(101)
}
