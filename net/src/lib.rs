//! The network protocols: ARP, IPv4, ICMP echo, UDP, TCP, and clients for DHCP
//! and DNS.
//!
//! `Stack` has no clock and does no input or output. Time, in milliseconds, and
//! frames go in; frames and the time of the next event come out. Whatever
//! happens, happens in a call, so tests can repeat it exactly.
//!
//! Nothing that arrives is trusted: lengths are checked before use, and whatever
//! the network can make grow has a limit.
//!
//! Left out: IPv6, fragments (incoming ones are dropped, ours are never needed),
//! selective acknowledgements, path MTU discovery (routers may fragment what we
//! send), and ICMP errors.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
extern crate alloc;

mod arp;
mod dhcp;
mod dns;
mod stack;
mod tcp;
mod wire;

pub use core::net::{Ipv4Addr, SocketAddrV4};
pub use dhcp::Config;
pub use stack::Stack;

use alloc::{boxed::Box, vec::Vec};
/// In milliseconds
type Time = u64;
/// Of a socket
pub type Id = u64;
/// Where unpredictable numbers come from. Whoever can guess them can interfere
/// with connections without seeing their packets.
pub type Random = Box<dyn FnMut() -> u32>;
type Packet = Vec<u8>;
type Result<T> = core::result::Result<T, abi::Errno>;
