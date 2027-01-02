//! Requests to a network card driver, the server "dev:net0" (then "dev:net1"...).
//!
//! The network stack connects, sends `OPEN` with the writing end of a pipe, and
//! polls the other end. Whenever something has happened, the driver puts a byte
//! into the pipe. The stack then empties the pipe first, and calls `RECEIVE`
//! until it gets no more frames. That order loses nothing.
//!
//! If the driver restarts, calls fail with `PeerGone` and the pipe ends. Connect
//! again, which fails with `NotFound` for a moment, and repeat the `OPEN`. Frames
//! that were on their way are lost, as on any network.
//!
//! No request makes the driver wait for the network. In answers, `op` is 0 or an
//! `Errno`.

/// Largest Ethernet frame: 14 bytes of header and 1500 of contents. Frames never
/// include the checksum at the end, and short ones need no padding.
pub const MAX_FRAME: usize = 1514;
pub const HEADER: usize = 14;

/// handles[0]: writing end of a pipe. Replaces the one of an earlier `OPEN`;
/// before the first, the driver throws away what arrives.
/// Answer: args[0] = MAC address, see `mac_from`; args[1] = 1 if there is a link.
pub const OPEN: u32 = 1;
/// data: one frame. The answer `Full` means that the card is busy: drop the
/// frame or try again later. Success does not mean that it has left yet.
pub const SEND: u32 = 2;
/// Answer: data = frames that have arrived, see `frames`, none if `len` is 0;
/// args[1] = 1 if there is a link. Accept `MAX_MESSAGE` bytes.
pub const RECEIVE: u32 = 3;

pub fn mac_to(mac: [u8; 6]) -> u64 {
    let [a, b, c, d, e, f] = mac;
    u64::from_le_bytes([a, b, c, d, e, f, 0, 0])
}
pub fn mac_from(v: u64) -> [u8; 6] {
    let [a, b, c, d, e, f, ..] = v.to_le_bytes();
    [a, b, c, d, e, f]
}

/// For drivers: add a frame to the `used` bytes of an answer to `RECEIVE`.
/// Returns the new number of bytes, or None if it does not fit.
pub fn add_frame(answer: &mut [u8], used: usize, frame: &[u8]) -> Option<usize> {
    let end = used + 2 + frame.len();
    let out = answer.get_mut(used..end)?;
    out[..2].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    out[2..].copy_from_slice(frame);
    Some(end)
}
/// For the network stack: the frames in an answer to `RECEIVE`. Each is preceded
/// by its length in two bytes, little-endian. Stops at the first impossible one.
pub fn frames(mut answer: &[u8]) -> impl Iterator<Item = &[u8]> {
    core::iter::from_fn(move || {
        let (len, rest) = answer.split_first_chunk::<2>()?;
        let (frame, rest) = rest.split_at_checked(u16::from_le_bytes(*len) as usize)?;
        answer = rest;
        Some(frame)
    })
}
