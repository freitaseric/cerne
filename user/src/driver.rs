//! For drivers of PCI devices: registers, DMA, interrupts and requests.
//! docs/drivers.md has a complete example; `abi::driver` is the contract.
use crate::{create_memory, close, dma_address, map_memory, poll, receive, reply, wait_interrupt};
use abi::{Errno, Message, PollItem, DRIVER_FD, MAX_MESSAGE, NO_HANDLE};
use alloc::vec::Vec;
use core::sync::atomic::{compiler_fence, Ordering::SeqCst};

type Result<T> = core::result::Result<T, Errno>;

/// The device this process was started for, from the program's arguments.
pub struct Device<'a>(&'a str);

impl<'a> Device<'a> {
    pub fn new(args: &'a str) -> Self {
        Self(args)
    }
    fn arg(&self, key: &str) -> Option<&'a str> {
        self.0.split(' ').find_map(|a| a.strip_prefix(key)?.strip_prefix('='))
    }
    /// (vendor, device)
    pub fn model(&self) -> (u16, u16) {
        let (vendor, device) = self.arg("pci").and_then(|m| m.split_once(':')).expect("not started as a driver");
        let number = |n| u16::from_str_radix(n, 16).unwrap();
        (number(vendor), number(device))
    }
    /// Is the driver supposed to misbehave on request?
    pub fn is_test(&self) -> bool {
        self.0.ends_with(" test")
    }
    /// Map the registers of memory BAR `n` (0 to 5). `NotFound` if it has none.
    pub fn registers(&self, n: u32) -> Result<Registers> {
        let key = [b'b', b'a', b'r', b'0' + n as u8];
        let bar = self.arg(core::str::from_utf8(&key).unwrap()).ok_or(Errno::NotFound)?;
        let mut numbers = bar.split(',').map(|n| n.parse::<usize>().unwrap());
        let mut next = || numbers.next().unwrap();
        let (fd, offset, size) = (next(), next(), next());
        Ok(Registers { base: unsafe { map_memory(fd as u64, 0)?.add(offset) }, size })
    }
}

/// A block of device registers. Accesses outside it panic. They happen one by one
/// and in order, also with respect to `Dma`.
#[derive(Clone, Copy)]
pub struct Registers {
    base: *mut u8,
    size: usize,
}

macro_rules! register {
    ($($read:ident $write:ident $t:ty),*) => { $(
        pub fn $read(&self, offset: usize) -> $t {
            let v = unsafe { self.at::<$t>(offset).read_volatile() };
            compiler_fence(SeqCst);
            v
        }
        pub fn $write(&self, offset: usize, v: $t) {
            compiler_fence(SeqCst);
            unsafe { self.at::<$t>(offset).write_volatile(v) }
        }
    )* };
}
impl Registers {
    fn at<T>(&self, offset: usize) -> *mut T {
        assert!(offset % size_of::<T>() == 0 && offset < self.size && self.size - offset >= size_of::<T>(), "register {offset:#x}");
        unsafe { self.base.add(offset) as *mut T }
    }
    pub fn size(&self) -> usize {
        self.size
    }
    register!(read8 write8 u8, read16 write16 u16, read32 write32 u32, read64 write64 u64);
}

/// Zeroed memory that the device can read and write too. Each page of 4 KiB is
/// contiguous for the device, but one page need not follow the other.
///
/// The kernel keeps it until this process ends, so get it once, at the start.
/// Getting the first one turns on the device's access to memory: reset the
/// device before.
pub struct Dma {
    base: *mut u8,
    pages: Vec<u64>,
}

impl Dma {
    pub fn new(pages: usize) -> Result<Self> {
        let fd = create_memory(pages as u64 * 4096)?;
        let base = map_memory(fd, 0)?;
        let pages = (0..pages as u64).map(|i| dma_address(fd, i)).collect::<Result<_>>()?;
        close(fd)?; // the mapping stays
        Ok(Self { base, pages })
    }
    /// Where the device finds the byte at `offset`.
    pub fn address(&self, offset: usize) -> u64 {
        self.pages[offset / 4096] + (offset % 4096) as u64
    }
    pub fn len(&self) -> usize {
        self.pages.len() * 4096
    }
    fn at<T>(&self, offset: usize, count: usize) -> *mut T {
        let bytes = size_of::<T>().checked_mul(count);
        let fits = offset <= self.len() && bytes.is_some_and(|b| b <= self.len() - offset);
        assert!(fits && offset % align_of::<T>() == 0, "{count} items at {offset:#x}");
        unsafe { self.base.add(offset) as *mut T }
    }
    /// Read a value that the device may change. `T` must be made of integers.
    pub fn read<T: Copy>(&self, offset: usize) -> T {
        let v = unsafe { self.at::<T>(offset, 1).read_volatile() };
        compiler_fence(SeqCst);
        v
    }
    pub fn write<T: Copy>(&self, offset: usize, v: T) {
        compiler_fence(SeqCst);
        unsafe { self.at::<T>(offset, 1).write_volatile(v) }
    }
    /// Copy out of it, when the device is done with this part.
    pub fn load(&self, offset: usize, out: &mut [u8]) {
        unsafe { out.as_mut_ptr().copy_from_nonoverlapping(self.at(offset, out.len()), out.len()) }
    }
    /// Copy into it, before telling the device.
    pub fn store(&self, offset: usize, data: &[u8]) {
        unsafe { self.at::<u8>(offset, data.len()).copy_from_nonoverlapping(data.as_ptr(), data.len()) }
    }
}

pub enum Event {
    /// The device has interrupted, perhaps more than once.
    Interrupt,
    /// A request is in the message. Answer it with this token, now or later.
    Request(u64),
    Timeout,
}

/// Wait for whatever comes first. `m` needs room for `MAX_MESSAGE` bytes.
pub fn next(m: &mut Message, timeout_ms: u64) -> Event {
    assert!(m.capacity >= MAX_MESSAGE as u64);
    loop {
        // This must come before every `poll`: it also unmasks an old interrupt line.
        if wait_interrupt(DRIVER_FD, 0).is_ok() {
            return Event::Interrupt;
        }
        match receive(DRIVER_FD, m, 0) {
            Ok(token) => return Event::Request(token),
            Err(Errno::TimedOut) => {}
            Err(_) => continue, // its handles do not fit; the kernel has refused it
        }
        if poll(&mut [PollItem { fd: DRIVER_FD, ready: 0 }], timeout_ms) == Ok(0) {
            return Event::Timeout;
        }
    }
}

/// Answer a request: `args` or an error, and `data` if it asked for some. An
/// error here only means that the caller has stopped waiting.
pub fn answer(token: u64, result: Result<[u64; 3]>, data: &[u8]) -> Result<()> {
    let (op, args) = match result {
        Ok(args) => (0, args),
        Err(e) => (e as u32, [0; 3]),
    };
    let (len, handles) = (data.len() as u64, [NO_HANDLE; 2]);
    reply(DRIVER_FD, token, &Message { op, attempt: 0, args, data: data.as_ptr() as u64, len, capacity: 0, handles, accept: 0, sender: 0 })
}
