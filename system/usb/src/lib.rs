//! The parts of the USB driver that do not touch the hardware: what devices say
//! about themselves, what their reports mean, and the layout of what the
//! controller reads. Tested on the computer that builds the system.
#![no_std]
extern crate alloc;

pub mod descriptor;
pub mod input;
pub mod layout;
pub mod report;

/// Speeds as the controller numbers them. Everything above is faster still.
pub const FULL: u8 = 1;
pub const LOW: u8 = 2;
pub const HIGH: u8 = 3;
pub const SUPER: u8 = 4;

#[cfg(test)]
mod tests;
