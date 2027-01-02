//! Requests to a block device driver. `args` are (unit, sector, sector count).
/// Units are below this; not all of them exist.
pub const UNITS: u64 = 32;
/// Answer: args[0] = size in sectors, 0 if there is no such unit or no disc
/// in it; args[1] = 1 for a CD drive.
pub const INFO: u32 = 1;
/// Answer: the data.
pub const READ: u32 = 2;
/// Answer: args[0] = sectors written.
pub const WRITE: u32 = 3;
pub const FLUSH: u32 = 4;
/// The computer is about to be turned off or restarted: flush all units and stop
/// the controller. No other request follows. `args` are not used.
pub const STOP: u32 = 5;
