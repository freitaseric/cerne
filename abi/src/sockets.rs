//! What programs ask of the network server, known as "net" (system/net).
//! `user::network` has functions for it.
//!
//! No request waits. What cannot be done yet is answered with `Busy`. Each
//! socket has a pipe, whose writing end its program sends along when it opens
//! the socket. After a `Busy`, the server puts a byte into the pipe once it is
//! worth trying again. So: try; if `Busy`, wait for the pipe with `Poll`, empty
//! it, and try again. Bytes without news are possible.
//!
//! A socket belongs to the process that opened it, and ends with `CLOSE` or when
//! the reading end of its pipe is closed, as happens when the process ends.
//!
//! In answers, `op` is 0 or an `Errno`. `Unreachable`: there is no network, or no
//! way to that address. `Quota`: too many sockets.
use core::net::{Ipv4Addr, SocketAddrV4};

pub const SERVER: &str = "net";

// These open a socket. handles[0]: writing end of a pipe. Answer: args[0] = id.

/// args: address. The connection is open once a `SEND` of no data succeeds. Until
/// then that is `Busy`, or `Refused`, or `TimedOut`.
pub const CONNECT: u32 = 1;
/// args: address, one of this computer's or 0.0.0.0 for all of them. Port 0
/// stands for any free one. Answer: args[1] = the address with the port.
pub const LISTEN: u32 = 2;
/// args: id of a listening socket. Answer: a socket for the oldest connection
/// that has come in; args[1] = address of the other side.
pub const ACCEPT: u32 = 3;
/// Datagrams. args: port, or 0 for any free one. Answer: args[1] = port.
pub const UDP: u32 = 4;
/// data: a name. `RECEIVE` returns its addresses, 4 bytes each, or `NotFound`.
pub const RESOLVE: u32 = 5;
/// args: address, whose port does not matter. Sends an echo request. `RECEIVE`
/// returns how many milliseconds the answer took, in 8 bytes, little-endian.
pub const PING: u32 = 6;

// These are for a socket: args[0] = id.

/// args[1]: address, for datagrams. Answer: args[0] = how many bytes were taken,
/// for a connection maybe less than all.
pub const SEND: u32 = 10;
/// args[1]: most bytes to return. Answer: data; args[1] = address of the sender
/// of a datagram. Of a connection, no data means that the other side has finished.
pub const RECEIVE: u32 = 11;
/// Nothing more will be sent on this connection; it can still receive.
pub const FINISH: u32 = 12;
/// What was sent before still arrives.
pub const CLOSE: u32 = 13;

/// Needs no socket. Answer: data = `Status`.
pub const STATUS: u32 = 20;

/// Addresses are numbers in messages.
pub fn address_to(a: SocketAddrV4) -> u64 {
    (a.ip().to_bits() as u64) << 16 | a.port() as u64
}
pub fn address_from(v: u64) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::from_bits((v >> 16) as u32), v as u16)
}

/// The state of the network. Addresses are 0.0.0.0 while there is none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Status {
    /// All 0 if there is no card that can be used
    pub mac: [u8; 6],
    /// Of the link, in Mbit/s; 0 without a link
    pub speed: u32,
    pub address: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub gateway: Ipv4Addr,
    pub dns: [Ipv4Addr; 3],
}
impl Status {
    pub const SIZE: usize = 34;
    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        let mut out = [0; Self::SIZE];
        out[..6].copy_from_slice(&self.mac);
        out[6..10].copy_from_slice(&self.speed.to_le_bytes());
        let [a, b, c] = self.dns;
        let addresses = [self.address, self.mask, self.gateway, a, b, c];
        out[10..].chunks_exact_mut(4).zip(addresses).for_each(|(o, a)| o.copy_from_slice(&a.octets()));
        out
    }
    pub fn from_bytes(r: [u8; Self::SIZE]) -> Self {
        let n = |at: usize| [r[at], r[at + 1], r[at + 2], r[at + 3]];
        let address = |i: usize| Ipv4Addr::from(n(10 + i * 4));
        Self {
            mac: [r[0], r[1], r[2], r[3], r[4], r[5]],
            speed: u32::from_le_bytes(n(6)),
            address: address(0),
            mask: address(1),
            gateway: address(2),
            dns: [address(3), address(4), address(5)],
        }
    }
}
