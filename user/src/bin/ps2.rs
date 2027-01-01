//! Driver for the PS/2 controller: keyboard and mouse. An ordinary process
//! that the kernel has granted ports 0x60 and 0x64 and two interrupt lines.
//! It sends `InputEvent`s to descriptor DRIVER_EVENTS_FD.
#![no_std]
#![no_main]
use user::io::{inb, outb};
use user::*;

entry!(main);

const DATA: u16 = 0x60;
const CONTROL: u16 = 0x64;
const HAS_DATA: u8 = 1;
const INPUT_FULL: u8 = 2;
const FROM_MOUSE: u8 = 0x20;
const ACK: u8 = 0xFA;

fn wait_for(mask: u8, value: u8) -> bool {
    let end = uptime_ms() + 200;
    while uptime_ms() < end {
        if (0..50).any(|_| inb(CONTROL) & mask == value) {
            return true;
        }
        sleep_ms(1);
    }
    false
}
fn control(command: u8) {
    wait_for(INPUT_FULL, 0);
    outb(CONTROL, command);
}
fn data(v: u8) {
    wait_for(INPUT_FULL, 0);
    outb(DATA, v);
}
fn answer() -> Option<u8> {
    wait_for(HAS_DATA, HAS_DATA).then(|| inb(DATA))
}
fn flush() {
    for _ in 0..64 {
        if inb(CONTROL) & HAS_DATA == 0 {
            break;
        }
        inb(DATA);
    }
}
fn to_mouse(v: u8) -> bool {
    control(0xD4);
    data(v);
    answer() == Some(ACK)
}

/// Returns the size of the mouse's packets, or None without a mouse.
fn set_up() -> Option<usize> {
    control(0xAD); // both devices quiet
    control(0xA7);
    flush();
    control(0x20);
    let config = answer().unwrap_or(0x45);
    control(0xA8);
    control(0x60);
    // Interrupts for both, clocks on, translation of scan codes to set 1
    data((config | 0x43) & !0x30);

    let mut packet = None;
    if to_mouse(0xF6) {
        // This sequence of sample rates turns on the wheel, if there is one.
        for rate in [200, 100, 80] {
            to_mouse(0xF3);
            to_mouse(rate);
        }
        let wheel = to_mouse(0xF2) && answer() == Some(3);
        to_mouse(0xF4); // start reporting
        packet = Some(if wheel { 4 } else { 3 });
    }
    control(0xAE);
    data(0xF4); // keyboard on
    answer();
    packet
}

fn main(_: &str) -> i64 {
    let packet_len = set_up();
    println!("ps2: keyboard{}", if packet_len.is_some() { " and mouse" } else { ", no mouse" });
    let mut extended = false;
    // Bytes of a 0xE1 sequence (the Pause key) still to skip
    let mut skip = 0;
    let (mut packet, mut have, mut last_byte) = ([0u8; 4], 0, 0);
    // Events are dropped when nobody reads them.
    let send = |e: InputEvent| {
        let _ = try_write(DRIVER_EVENTS_FD, &e.to_bytes());
    };
    loop {
        let status = inb(CONTROL);
        if status & HAS_DATA == 0 {
            // The time limit makes a lost interrupt harmless.
            let _ = wait_interrupt(DRIVER_FD, 500);
            continue;
        }
        let byte = inb(DATA);
        if status & FROM_MOUSE != 0 {
            let Some(len) = packet_len else { continue };
            // Get back in step after a lost byte: packets arrive without
            // pauses, and bit 3 of their first byte is always set.
            let now = uptime_ms();
            if now - last_byte > 200 {
                have = 0;
            }
            last_byte = now;
            if have == 0 && byte & 8 == 0 {
                continue;
            }
            packet[have] = byte;
            have += 1;
            if have < len {
                continue;
            }
            have = 0;
            let [flags, x, y, wheel] = packet;
            if flags & 0xC0 != 0 {
                continue; // overflow: the numbers are meaningless
            }
            let x = x as i16 - ((flags as i16) << 4 & 0x100);
            let y = y as i16 - ((flags as i16) << 3 & 0x100);
            let wheel = if len == 4 { ((wheel << 4) as i8 >> 4) as i16 } else { 0 };
            send(InputEvent { kind: InputEvent::MOUSE, state: flags & 7, x, y: -y, wheel });
            continue;
        }
        match byte {
            _ if skip > 0 => skip -= 1,
            0xE0 => extended = true,
            0xE1 => skip = 2,
            // Answers, not keys. (0xAA can be one too, but is also "shift released".)
            0xFA | 0xFE | 0x00 | 0xFF => {}
            _ => {
                let code = (byte & 0x7F) as i16 + if extended { 0x80 } else { 0 };
                extended = false;
                // The controller surrounds some keys with imaginary shifts.
                if code != 0xAA && code != 0xB6 {
                    send(InputEvent { kind: InputEvent::KEY, state: (byte < 0x80) as u8, x: code, ..Default::default() });
                }
            }
        }
    }
}
