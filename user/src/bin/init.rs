//! The first program: runs the network server, and the desktop, again if they
//! crash, or a shell on the serial console if there is no screen.
#![no_std]
#![no_main]
use user::*;

entry!(main);

fn main(_: &str) -> i64 {
    let mut network = spawn("/bin/net", "");
    // Returns the exit code once the program ends.
    let mut run = |path| {
        let program = spawn(path, "")?;
        loop {
            match wait(0)? {
                (pid, code) if pid == program => return Ok::<i64, Errno>(code),
                (pid, _) if network == Ok(pid) => {
                    sleep_ms(500);
                    network = spawn("/bin/net", "");
                }
                _ => {}
            }
        }
    };
    while let Ok(code) = run("/bin/desktop") {
        match code {
            0 => return 0, // shut down by the user
            2 => break,
            _ => println!("the desktop ended with code {code}; starting it again"),
        }
        sleep_ms(500);
    }
    println!("no usable screen; starting a shell here");
    run("/bin/sh").unwrap_or(1)
}
