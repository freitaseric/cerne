//! What the kernel gives to a process that drives a PCI device. docs/drivers.md
//! explains it, and `user::driver` has functions for it.
//!
//! Arguments, separated by spaces:
//! - `pci=8086:10d3`, the vendor and device, in hexadecimal;
//! - `bar0=5,0,131072` for each block of registers (memory BAR) that the device
//!   has: a descriptor for `MapMemory`, where in that memory the block starts
//!   (not 0 if it is smaller than a page), and its size;
//! - `test` if the tests are running.
//!
//! Descriptors: `DRIVER_FD` for requests and interrupts, and for input devices
//! `DRIVER_EVENTS_FD`. `WaitInterrupt` returns 1 for the device's interrupt.
//!
//! The device cannot use DMA or send interrupts until the first `DmaAddress`, so
//! whatever an earlier driver left it doing must be stopped before that.

/// Servers whose names begin like this are drivers, started by the kernel.
/// `Listen` refuses such names.
pub const PREFIX: &str = "dev:";
