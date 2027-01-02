//! The contract between kernel and user programs. Both sides compile against
//! this crate, so numbers and flags cannot drift apart.
//!
//! Convention: `int 0x80`, number in rax, arguments in rdi, rsi, rdx, r10.
//! The result comes back in rax; negative values are `-(Errno as i64)`.
#![no_std]

pub mod audio;
pub mod block;
pub mod driver;
pub mod gui;
mod input;
pub mod net;
pub mod sockets;
pub use input::InputEvent;

macro_rules! numbered {
    ($(#[$m:meta])* $name:ident : $repr:ty { $($(#[$vm:meta])* $v:ident = $n:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr($repr)]
        pub enum $name { $($(#[$vm])* $v = $n),* }
        impl $name {
            pub fn from_raw(n: $repr) -> Option<Self> {
                match n { $($n => Some(Self::$v),)* _ => None }
            }
        }
    };
}

numbered!(Sys: u64 {
    /// (code)
    Exit = 0,
    /// (fd, ptr, len) -> bytes
    Write = 1,
    /// (fd, ptr, len) -> bytes, 0 at end of file
    Read = 2,
    /// (path, path_len, flags) -> fd
    Open = 3,
    /// (fd)
    Close = 4,
    /// (path, path_len, args, args_len) -> pid. The child inherits fds 0..=2.
    Spawn = 5,
    /// (pid or 0 for any child, *mut i64 exit code) -> pid
    Wait = 6,
    Yield = 7,
    /// (milliseconds)
    Sleep = 8,
    GetPid = 9,
    /// (bytes) -> old end of heap
    GrowHeap = 10,
    /// (path, path_len)
    Unlink = 11,
    /// (path, path_len)
    Mkdir = 12,
    /// (fd, *mut DirEntry) -> 1 if an entry was written, 0 at the end
    ReadDir = 13,
    /// () -> milliseconds since boot
    Uptime = 14,
    /// (weight) -> old weight. A process may only lower its own share.
    LowerWeight = 15,
    /// (fd, absolute offset)
    Seek = 16,
    /// (pid): end a process. Only processes can be killed, not kernel tasks.
    Kill = 17,
    /// (name, name_len) -> fd. Become the server known by this name.
    Listen = 18,
    /// (name, name_len) -> fd, for `Call`
    Connect = 19,
    /// (fd, *mut Message, timeout ms): send a request, wait for the answer,
    /// which replaces the message.
    Call = 20,
    /// (fd, *mut Message, timeout ms) -> token of the request received
    Receive = 21,
    /// (fd, token, *const Message)
    Reply = 22,
    /// (fd, timeout ms) -> bit mask of interrupt lines that fired.
    /// Drivers only.
    WaitInterrupt = 23,
    /// (*mut [u64; 2]): create a pipe, as (reading fd, writing fd)
    Pipe = 24,
    /// (fd, ptr, len): write all of it to a pipe now, or fail with `Full`
    TryWrite = 25,
    /// (*mut PollItem, count, timeout ms) -> number of items that are ready
    Poll = 26,
    /// (size) -> fd of zeroed memory that can be shared through messages
    CreateMemory = 27,
    /// (fd, size) -> address. Fails if the memory is smaller than `size`.
    MapMemory = 28,
    /// (address)
    UnmapMemory = 29,
    /// (*mut DisplayInfo) -> fd of the screen's memory, for one program at a time
    Display = 30,
    /// Like `Wait`, but fails with `TimedOut` if no child has finished yet.
    TryWait = 31,
    /// (fd, target): make `target` refer to what `fd` does
    Duplicate = 32,
    /// (name, name_len): set up an empty disk, such as "disk0", as /disk.
    /// `Exists` if the disk is not empty or there is a /disk already. `Denied` if
    /// the system was started from the installation medium.
    PrepareDisk = 33,
    /// (fd of memory from `CreateMemory`, page number) -> physical address, for
    /// a device to read and write. Only for drivers of PCI devices, others get
    /// `Denied`. See `driver`.
    DmaAddress = 34,
    /// (path, path_len, new path, its length): move a file or directory within
    /// a file system; between two, `OtherFileSystem`. A file replaces a file of
    /// the new name, at once, even if the power fails; otherwise `Exists`.
    /// `Busy` if the file to replace is open. `Invalid` for a directory into
    /// itself.
    Rename = 35,
    /// (path, path_len, *mut FileInfo)
    FileInfo = 36,
    /// (path, path_len, *mut DiskInfo): about the file system that holds the path
    DiskInfo = 37,
    /// (name, name_len): erase a disk, such as "disk0", and install the system on
    /// it. ALL ITS DATA IS LOST. Returns once this has begun; /sys/install tells
    /// how it goes on. Only if the system was started from the installation
    /// medium, and not for that medium or a removable disk: `Denied`. `NoSpace`
    /// if the disk is too small, `Busy` while another installation is running.
    InstallDisk = 38,
    /// (a `Power`): end all programs, then turn the computer off or restart it.
    /// Returns at once, but the caller is ended, too, so save everything before.
    /// Only for programs of the system, others get `Denied`.
    Power = 39,
});

numbered!(Power: u64 {
    Off = 1,
    Restart = 2,
});

numbered!(Errno: i64 {
    NotFound = 1,
    Exists = 2,
    NotDir = 3,
    IsDir = 4,
    NotEmpty = 5,
    Busy = 6,
    Io = 7,
    NoSpace = 8,
    NoMemory = 9,
    /// A per-process limit was reached.
    Quota = 10,
    BadFd = 11,
    /// A pointer passed to a system call was not valid user memory.
    Fault = 12,
    Invalid = 13,
    Denied = 14,
    NotExecutable = 15,
    NoSuchCall = 16,
    NoChild = 17,
    TooBig = 18,
    /// The server ended before it answered.
    PeerGone = 19,
    TimedOut = 20,
    /// The waiting process is being killed.
    Interrupted = 21,
    /// There is no room right now.
    Full = 22,
    /// The two paths are in different file systems; copy the file instead.
    OtherFileSystem = 23,
    /// The other computer does not accept connections there.
    Refused = 24,
    /// There is no network, or no way to that address.
    Unreachable = 25,
});

pub const O_READ: u64 = 1;
pub const O_WRITE: u64 = 2;
pub const O_CREATE: u64 = 4;
pub const O_TRUNC: u64 = 8;

/// Exit code of a process the kernel killed is `KILLED + cpu exception number`.
pub const KILLED: i64 = 256;
/// Exit code of a process that was ended by `Kill`.
pub const KILLED_ON_REQUEST: i64 = 512;
pub const FOREVER: u64 = u64::MAX;
/// Most data one message can carry.
pub const MAX_MESSAGE: usize = 32 << 10;
/// Largest piece of shared memory.
pub const MAX_SHARED: u64 = 32 << 20;
pub const MAX_POLL: usize = 64;
/// The descriptor on which a driver process receives its requests.
pub const DRIVER_FD: u64 = 3;
/// Where an input driver writes its events.
pub const DRIVER_EVENTS_FD: u64 = 4;
pub const DEFAULT_WEIGHT: u64 = 64;
pub const NAME_MAX: usize = 59;
pub const PATH_MAX: usize = 256;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DirEntry {
    pub size: u64,
    pub is_dir: u8,
    pub name_len: u8,
    pub name: [u8; NAME_MAX],
    pub _pad: [u8; 3],
}

impl DirEntry {
    pub const EMPTY: Self = Self { size: 0, is_dir: 0, name_len: 0, name: [0; NAME_MAX], _pad: [0; 3] };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FileInfo {
    pub size: u64,
    /// When the contents last changed: seconds since 1970, in the time zone of
    /// /dev/clock. 0 if unknown, as for everything that is not on a disk.
    pub modified: u64,
    pub is_dir: u8,
    pub _pad: [u8; 7],
}

/// In bytes
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskInfo {
    pub total: u64,
    pub free: u64,
}

/// What `Call`, `Receive` and `Reply` point to.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Message {
    /// In a request, what to do. In an answer, 0 or an error, by convention.
    pub op: u32,
    /// Above 0 if this request may have been carried out before.
    pub attempt: u32,
    pub args: [u64; 3],
    /// Address of the data to send, and where received data goes.
    pub data: u64,
    /// Bytes to send; afterwards, bytes received.
    pub len: u64,
    /// Room for received data.
    pub capacity: u64,
    /// Descriptors to send along, or NO_HANDLE. Files, pipes and shared memory
    /// can be sent. Received ones appear as new descriptors.
    pub handles: [u64; 2],
    /// How many descriptors the receiver is willing to take; others are dropped.
    pub accept: u64,
    /// Filled in by the kernel on `Receive`: the pid of the caller.
    pub sender: u64,
}

pub const NO_HANDLE: u64 = u64::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PollItem {
    pub fd: u64,
    /// Set to 1 if: a file, device or pipe can be read; the reader of a pipe
    /// that we write to is gone; a server has a request or, if it is a driver, an
    /// interrupt; a client's server is gone.
    pub ready: u64,
}

/// A screen with pixels of the form 0x00RRGGBB.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    /// Pixels from one row to the next
    pub stride: u32,
    pub _pad: u32,
}
