//! The first program: runs the network server and the desktop, again if they
//! crash, or a shell on the serial console if there is no screen.
#![no_std]
#![no_main]
use user::*;

entry!(main);

fn main(_: &str) -> i64 {
    let mut network = spawn("/bin/net", "");
    while let Ok(desktop) = spawn("/bin/desktop", "") {
        let code = loop {
            match wait(0) {
                Ok((pid, code)) if pid == desktop => break code,
                Ok((pid, _)) if network == Ok(pid) => {
                    sleep_ms(500);
                    network = spawn("/bin/net", "");
                }
                _ => {}
            }
        };
        match code {
            0 => return 0, // shut down by the user
            2 => break,
            _ => println!("the desktop ended with code {code}; starting it again"),
        }
        sleep_ms(500);
    }
    println!("no usable screen; starting a shell here");
    spawn("/bin/sh", "").and_then(wait).map_or(1, |r| r.1)
}
