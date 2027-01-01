//! The contract between kernel and user programs. Both sides compile against
//! this crate, so numbers and flags cannot drift apart.
//!
//! Convention: `int 0x80`, number in rax, arguments in rdi, rsi, rdx, r10.
//! The result comes back in rax; negative values are `-(Errno as i64)`.
#![no_std]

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
/// The descriptor on which a driver process receives its requests.
pub const DRIVER_FD: u64 = 3;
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
}

/// Requests to a block device driver. `args` are (unit, sector, sector count).
pub mod block {
    pub const UNITS: u64 = 4;
    /// Answer: args[0] = size in sectors, 0 if there is no such unit.
    pub const INFO: u32 = 1;
    /// Answer: the data.
    pub const READ: u32 = 2;
    /// Answer: args[0] = sectors written.
    pub const WRITE: u32 = 3;
    pub const FLUSH: u32 = 4;
}
