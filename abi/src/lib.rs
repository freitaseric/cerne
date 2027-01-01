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
    /// `Exists` if the disk is not empty or there is a /disk already.
    PrepareDisk = 33,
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

/// Requests to a block device driver. `args` are (unit, sector, sector count).
pub mod block {
    pub const UNITS: u64 = 4;
    /// Answer: args[0] = size in sectors, 0 if there is no such unit or no disc
    /// in it; args[1] = 1 for a CD drive.
    pub const INFO: u32 = 1;
    /// Answer: the data.
    pub const READ: u32 = 2;
    /// Answer: args[0] = sectors written.
    pub const WRITE: u32 = 3;
    pub const FLUSH: u32 = 4;
}

pub const NO_HANDLE: u64 = u64::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PollItem {
    pub fd: u64,
    /// Set to 1 if: a file, device or pipe can be read; the reader of a pipe
    /// that we write to is gone; a server has a request; a client's server is gone.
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

/// What /dev/input delivers.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InputEvent {
    pub kind: u8,
    /// Key: 1 if pressed, 0 if released. Mouse: bit 0 left, 1 right, 2 middle.
    pub state: u8,
    /// Key: PC/AT set 1 scan code, plus 0x80 for the 0xE0 group. Mouse: motion.
    pub x: i16,
    /// Mouse: motion, down is positive
    pub y: i16,
    /// Mouse: wheel, down is positive
    pub wheel: i16,
}
impl InputEvent {
    pub const SIZE: usize = 8;
    pub const KEY: u8 = 1;
    pub const MOUSE: u8 = 2;
    pub fn to_bytes(self) -> [u8; 8] {
        let ([a, b], [c, d], [e, f]) = (self.x.to_le_bytes(), self.y.to_le_bytes(), self.wheel.to_le_bytes());
        [self.kind, self.state, a, b, c, d, e, f]
    }
    pub fn from_bytes(r: [u8; 8]) -> Self {
        let n = |i: usize| i16::from_le_bytes([r[i], r[i + 1]]);
        Self { kind: r[0], state: r[1], x: n(2), y: n(4), wheel: n(6) }
    }
}

/// The protocol between the desktop, known as "desktop", and its programs.
pub mod gui {
    pub const SERVER: &str = "desktop";
    /// args: width, height. data: title. handles: pixel memory, one u32 per
    /// pixel without padding; writing end of a pipe for events.
    /// Answer: args[0] = window id.
    pub const OPEN: u32 = 1;
    /// args: id. The window's pixels have changed.
    pub const PRESENT: u32 = 2;
    /// args: id. data: new title.
    pub const TITLE: u32 = 3;
    /// args: id
    pub const CLOSE: u32 = 4;
    pub const MAX_WIDTH: u64 = 2048;
    pub const MAX_HEIGHT: u64 = 2048;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Event {
        /// `ch` is the text the key produces, if any.
        Key { code: u16, ch: Option<char>, mods: u16 },
        /// Position inside the window; negative or beyond it while dragging
        Down { x: i16, y: i16 },
        /// Motion while the button is held
        Drag { x: i16, y: i16 },
        Up { x: i16, y: i16 },
        /// Down is positive.
        Wheel { by: i16, x: i16, y: i16 },
        /// The user wants the window closed.
        Close,
        /// The window got or lost the keyboard.
        Focus(bool),
    }
    pub const SHIFT: u16 = 1;
    pub const CTRL: u16 = 2;
    pub const ALT: u16 = 4;

    pub const EVENT_SIZE: usize = 12;
    impl Event {
        pub fn to_bytes(self) -> [u8; EVENT_SIZE] {
            let (kind, a, b, c) = match self {
                Event::Key { code, ch, mods } => (1, code, mods, ch.map_or(0, |c| c as u32)),
                Event::Down { x, y } => (2, x as u16, y as u16, 0),
                Event::Drag { x, y } => (3, x as u16, y as u16, 0),
                Event::Up { x, y } => (4, x as u16, y as u16, 0),
                Event::Wheel { by, x, y } => (5, by as u16, x as u16, y as u16 as u32),
                Event::Close => (6, 0, 0, 0),
                Event::Focus(on) => (7, on as u16, 0, 0),
            };
            let mut r = [0; EVENT_SIZE];
            r[0] = kind;
            r[2..4].copy_from_slice(&a.to_le_bytes());
            r[4..6].copy_from_slice(&b.to_le_bytes());
            r[8..12].copy_from_slice(&c.to_le_bytes());
            r
        }
        pub fn from_bytes(r: [u8; EVENT_SIZE]) -> Option<Self> {
            let (a, b) = (u16::from_le_bytes([r[2], r[3]]), u16::from_le_bytes([r[4], r[5]]));
            let c = u32::from_le_bytes([r[8], r[9], r[10], r[11]]);
            let (x, y) = (a as i16, b as i16);
            Some(match r[0] {
                1 => Event::Key { code: a, ch: char::from_u32(c).filter(|&c| c != '\0'), mods: b },
                2 => Event::Down { x, y },
                3 => Event::Drag { x, y },
                4 => Event::Up { x, y },
                5 => Event::Wheel { by: x, x: y, y: c as i16 },
                6 => Event::Close,
                7 => Event::Focus(a != 0),
                _ => return None,
            })
        }
    }
}
