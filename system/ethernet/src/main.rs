//! Driver for Intel's wired network cards. `abi::net` is what programs say to it.
#![no_std]
#![no_main]

extern crate alloc;

mod nic;
mod test;

use nic::Nic;
use user::driver::{answer, next, Device, Event};
use user::*;

entry!(main);

/// Only in tests: stop sending, without telling anybody.
const HANG: u32 = 1000;

fn main(args: &str) -> i64 {
    if args.starts_with("pci=") {
        drive(args)
    } else {
        test::main(args)
    }
}

fn drive(args: &str) -> i64 {
    let device = Device::new(args);
    let mut nic = Nic::new(&device);

    // Writing end of the client's pipe
    let mut client: Option<u64> = None;
    let mut out = alloc::vec![0; MAX_MESSAGE];
    let mut buf = alloc::vec![0; MAX_MESSAGE];
    let mut m = message(0, [0; 3], &mut buf, 0);
    m.accept = 1;
    loop {
        let token = match next(&mut m, 1000) {
            Event::Request(token) => token,
            Event::Interrupt | Event::Timeout => {
                look(&mut nic, &mut client);
                continue;
            }
        };
        let mut handle = (m.handles[0] != NO_HANDLE).then_some(m.handles[0]);
        let mut len = 0;
        let result = match m.op {
            // This write finds out whether it is a pipe.
            net::OPEN => match handle.map(|pipe| try_write(pipe, &[1])) {
                Some(Ok(())) => {
                    core::mem::swap(&mut client, &mut handle);
                    nic.discard();
                    Ok(())
                }
                _ => Err(Errno::Invalid),
            },
            net::SEND => nic.send(&buf[..m.len as usize]),
            net::RECEIVE => {
                while let Some(end) = nic.oldest().and_then(|frame| net::add_frame(&mut out, len, frame)) {
                    len = end;
                    nic.take();
                }
                Ok(())
            }
            net::STATUS => {
                len = net::Counters::SIZE;
                out[..len].copy_from_slice(&nic.counters().to_bytes());
                Ok(())
            }
            HANG if device.is_test() => {
                nic.hang();
                Ok(())
            }
            _ => Err(Errno::Invalid),
        };
        handle.map(close);
        let _ = answer(token, result.map(|()| [net::mac_to(nic.mac), nic.speed, 0]), &out[..len]);
        // Whoever keeps trying leaves no time for a timeout, which finds a stuck card.
        if result == Err(Errno::Full) {
            look(&mut nic, &mut client);
        }
    }
}

/// See what the card has done, and tell the client if there is news.
fn look(nic: &mut Nic, client: &mut Option<u64>) {
    if !nic.look() {
        return;
    }
    // A full pipe is fine: the client has something to read.
    if client.is_some_and(|pipe| matches!(try_write(pipe, &[1]), Ok(()) | Err(Errno::Full))) {
        return;
    }
    client.take().map(close);
    nic.discard();
}
