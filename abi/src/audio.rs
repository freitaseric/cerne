//! Messages between programs and the driver of a sound card, which mixes what
//! they play. `user::audio` has functions for all of this.
//!
//! A program connects to "dev:audio0" and sends `OPEN`. `NotFound` means that this
//! card has nothing to play on, so try the next number. The stream belongs to the
//! process that opened it, and lasts as long as the reading end of its pipe: to
//! close it, close the pipe. What was queued is then not played any more.
//!
//! The driver puts a byte into the pipe when there is room again after a `WRITE`
//! that was not taken whole, and when it has used up everything that was written.
//! Bytes without news are possible.
//!
//! A stream that runs dry is silent and goes on with the next `WRITE`. If the
//! driver restarts, calls fail with `PeerGone`. Connect again, which fails with
//! `NotFound` for a moment, and open a new stream.
//!
//! Samples are signed, 16 bits, low byte first; of two channels, left comes first.
//! A frame is one sample for each channel. Volumes go from 0 to `MAX_VOLUME` and
//! are made for the ear: half of it sounds about half as loud.

pub const MAX_VOLUME: u64 = 100;
/// Frames that a stream can hold: a second at 48 kHz
pub const QUEUE: usize = 48_000;
/// Positions that are set may not be higher, so that there is room to count.
pub const MAX_POSITION: u64 = 1 << 62;

/// args: frames per second, 8000 to 192000; channels, 1 or 2; the position to
/// start counting from. handles[0]: writing end of a pipe.
/// Answer: args[0] = the stream, for the requests below. `Invalid` if the driver
/// cannot convert this rate; it can for all the usual ones. `Quota` if this
/// program or all together have too many.
pub const OPEN: u32 = 1;
/// args[0]: stream. data: whole frames, or nothing to only ask for the state.
/// Answer: args = frames taken, which may be fewer, even 0; the position, which is
/// the number of frames heard so far; frames that wait in the queue.
pub const WRITE: u32 = 2;
/// args: stream; volume; 1 to pause, 0 to play. Answer as for `WRITE`.
pub const CONTROL: u32 = 3;
/// args: stream; what the position shall be now. Forget what is queued, to go on
/// from elsewhere. Answer as for `WRITE`.
pub const DISCARD: u32 = 4;
/// args: volume of everything; 1 to mute, 0 not to. Either can be `KEEP`.
/// Answer: args = the volume; 1 if it is muted.
pub const SYSTEM_VOLUME: u32 = 5;
pub const KEEP: u64 = u64::MAX;
/// Answer: args = how often the driver itself was too late, and for how many
/// frames that interrupted the sound of all programs.
pub const STATISTICS: u32 = 6;
