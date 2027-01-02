//! The parts of the sound driver that do not touch the hardware: mixing and
//! converting what programs play, and finding the way through a codec. Tested on
//! the computer that builds the system.
#![no_std]
extern crate alloc;

pub mod codec;
pub mod mix;
pub mod resample;

/// A sample for the left and one for the right side
pub type Frame = [i16; 2];

#[cfg(test)]
mod tests;
