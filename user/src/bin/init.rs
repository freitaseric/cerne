//! The first program: runs the desktop, again if it crashes, or a shell on the
//! serial console if there is no screen.
#![no_std]
#![no_main]
use user::*;

entry!(main);

fn main(_: &str) -> i64 {
    loop {
        match spawn("/bin/desktop", "").and_then(wait) {
            Ok((_, 0)) => return 0, // shut down by the user
            Ok((_, 2)) | Err(_) => break,
            Ok((_, code)) => println!("the desktop ended with code {code}; starting it again"),
        }
        sleep_ms(500);
    }
    println!("no usable screen; starting a shell here");
    spawn("/bin/sh", "").and_then(wait).map_or(1, |r| r.1)
}
