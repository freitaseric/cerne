//! Driver for USB controllers of the xHCI kind, and for the hubs, keyboards and
//! mice behind them. It sends `InputEvent`s to descriptor DRIVER_EVENTS_FD.
//!
//! - `xhci.rs`: the controller's registers and rings
//! - `bus.rs`: finding devices and talking to them, one request at a time
//! - `hub.rs`, `hid.rs`: one file for each class of devices
//! - `lib.rs`: everything that needs no hardware
//!
//! While the driver waits for one device, `Host::wait` keeps serving the others.
#![no_std]
#![no_main]
extern crate alloc;

mod bus;
mod hid;
mod hub;
mod xhci;

use bus::{Host, Wanted};
use user::driver::Device;
use user::*;

entry!(main);

fn main(args: &str) -> i64 {
    let mut host = Host::new(Device::new(args).registers(0).unwrap());
    loop {
        host.work();
        host.wait(Wanted::Work, FOREVER);
    }
}
