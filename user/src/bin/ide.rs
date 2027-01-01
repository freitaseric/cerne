//! Driver for IDE/ATA disks: programmed I/O, 28-bit addressing (up to 128 GiB).
//!
//! An ordinary process. The kernel has granted it the controller's ports and
//! interrupt lines, and sends requests to descriptor DRIVER_FD. It may crash at
//! any point: the kernel starts a new instance and repeats the request.
//!
//! Arguments: "unit-pair,io-port,control-port" per channel, and optionally "test".
#![no_std]
#![no_main]
use core::arch::asm;
use user::io::{inb, outb, read_words, write_words};
use user::*;

entry!(main);

const SECTOR: usize = 512;
const IDENTIFY: u8 = 0xEC;
const READ: u8 = 0x20;
const WRITE: u8 = 0x30;
const FLUSH: u8 = 0xE7;
const BUSY: u8 = 0x80;
const FAULT: u8 = 0x20;
const DATA_READY: u8 = 0x08;
const ERROR: u8 = 0x01;
/// Below the kernel's own limit, so that a broken disk is reported as such.
const TIMEOUT_MS: u64 = 12_000;

#[derive(Clone, Copy)]
struct Channel {
    io: u16,
    control: u16,
}
#[derive(Clone, Copy)]
struct Disk {
    channel: Channel,
    slave: bool,
    sectors: u64,
}

fn main(args: &str) -> i64 {
    let mut disks = [None; block::UNITS as usize];
    for channel in args.split(' ').filter(|a| a.contains(',')) {
        let mut numbers = channel.split(',').map(|n| n.parse::<u16>().unwrap());
        let mut next = || numbers.next().unwrap();
        let (pair, channel) = (next() as usize, Channel { io: next(), control: next() });
        channel.reset();
        for slave in [false, true] {
            disks[pair * 2 + slave as usize] = channel.identify(slave);
        }
    }
    let test = args.ends_with("test");
    let mut buf = [0; MAX_MESSAGE];
    loop {
        let mut m = message(0, [0; 3], &mut buf, 0);
        let token = receive(DRIVER_FD, &mut m, FOREVER).unwrap();
        let chaos = test && m.op == block::WRITE && m.attempt == 0 && buf.starts_with(b"CHAOS ");
        let result = serve(&disks, &m, &mut buf, chaos);
        m.len = 0;
        m.op = 0;
        match result {
            Ok(Answer::Value(v)) => m.args[0] = v,
            Ok(Answer::Data(n)) => m.len = n as u64,
            Err(e) => m.op = e as u32,
        }
        // An error only means that the kernel has stopped waiting.
        let _ = reply(DRIVER_FD, token, &m);
    }
}

enum Answer {
    Value(u64),
    Data(usize),
}

fn serve(disks: &[Option<Disk>], m: &Message, buf: &mut [u8], chaos: bool) -> Result<Answer> {
    let [unit, sector, count] = m.args;
    let disk = disks.get(unit as usize).copied().flatten();
    if m.op == block::INFO {
        return Ok(Answer::Value(disk.map_or(0, |d| d.sectors)));
    }
    let disk = disk.ok_or(Errno::NotFound)?;
    let ch = disk.channel;
    if m.op == block::FLUSH {
        ch.command(disk.slave, 0, 0, FLUSH)?;
        return ch.wait(false).map(|_| Answer::Value(0));
    }
    let len = count as usize * SECTOR;
    let end = sector.checked_add(count).ok_or(Errno::Invalid)?;
    if count == 0 || count > 128 || len > buf.len() || end > disk.sectors {
        return Err(Errno::Invalid);
    }
    let data = &mut buf[..len];
    match m.op {
        block::READ => {
            ch.command(disk.slave, sector as u32, count as u8, READ)?;
            for s in data.chunks_mut(SECTOR) {
                ch.wait(true)?;
                read_words(ch.io, s);
            }
            Ok(Answer::Data(len))
        }
        block::WRITE if m.len == len as u64 => {
            ch.command(disk.slave, sector as u32, count as u8, WRITE)?;
            for (i, s) in data.chunks(SECTOR).enumerate() {
                ch.wait(true)?;
                if chaos && i == 2 {
                    write_words(ch.io, &s[..200]);
                    return Ok(fail_on_purpose(&buf[6..16], count));
                }
                write_words(ch.io, s);
            }
            ch.wait(false)?;
            Ok(Answer::Value(count))
        }
        _ => Err(Errno::Invalid),
    }
}

/// For the tests: fail in the middle of a sector.
fn fail_on_purpose(how: &[u8], count: u64) -> Answer {
    match how.split(|&b| b == 0).next().unwrap() {
        b"panic" => panic!("asked to panic"),
        b"hang" => loop {
            core::hint::spin_loop();
        },
        b"wild" => unsafe { (0xFFFF_FFFF_8010_0000 as *mut u8).write_volatile(0) },
        b"port" => unsafe { asm!("out dx, al", in("dx") 0x3F8u16, in("al") 0u8) }, // the console's
        _ => return Answer::Value(12345), // not a possible answer
    }
    // The access should have ended us. Claim success, which the test will find
    // to be a lie.
    Answer::Value(count)
}

impl Channel {
    fn status(&self) -> u8 {
        inb(self.control)
    }
    /// Status is valid 400 ns after a command or drive change: about four reads.
    fn settle(&self) {
        for _ in 0..4 {
            self.status();
        }
    }
    /// Bring both drives to a known state: an earlier instance may have died in
    /// the middle of a transfer.
    fn reset(&self) {
        outb(self.control, 4);
        sleep_ms(1);
        outb(self.control, 0); // interrupts on
        sleep_ms(2);
        let start = uptime_ms();
        // 0xFF: no controller channel behind these ports
        while self.status() & BUSY != 0 && self.status() != 0xFF && uptime_ms() - start < TIMEOUT_MS / 2 {
            sleep_ms(1);
        }
    }
    /// Wait until the drive is idle or, with `data`, ready to move a sector.
    fn wait(&self, data: bool) -> Result<()> {
        self.settle();
        let start = uptime_ms();
        loop {
            for _ in 0..20 {
                let s = self.status();
                if s & BUSY == 0 {
                    if s & (ERROR | FAULT) != 0 {
                        return Err(Errno::Io);
                    }
                    if !data || s & DATA_READY != 0 {
                        inb(self.io + 7); // tells the drive its interrupt was seen
                        return Ok(());
                    }
                }
            }
            if uptime_ms() - start > TIMEOUT_MS {
                return Err(Errno::Io);
            }
            // The time limit makes a lost interrupt slow, not fatal.
            let _ = wait_interrupt(DRIVER_FD, 10);
        }
    }
    fn command(&self, slave: bool, lba: u32, count: u8, command: u8) -> Result<()> {
        let _ = self.wait(false); // an old error does not matter here
        outb(self.io + 6, 0xE0 | (slave as u8) << 4 | ((lba >> 24) as u8 & 0x0F));
        self.settle();
        outb(self.io + 2, count);
        outb(self.io + 3, lba as u8);
        outb(self.io + 4, (lba >> 8) as u8);
        outb(self.io + 5, (lba >> 16) as u8);
        outb(self.io + 7, command);
        Ok(())
    }
    fn identify(self, slave: bool) -> Option<Disk> {
        outb(self.io + 6, 0xE0 | (slave as u8) << 4);
        self.settle();
        if matches!(self.status(), 0 | 0xFF) {
            return None; // nothing attached
        }
        self.command(slave, 0, 0, IDENTIFY).ok()?;
        self.settle();
        if self.status() == 0 {
            return None;
        }
        self.wait(true).ok()?; // CD drives report an error here
        let mut id = [0; SECTOR];
        read_words(self.io, &mut id);
        let sectors = u32::from_le_bytes(id[120..124].try_into().unwrap()) as u64;
        (sectors > 0).then_some(Disk { channel: self, slave, sectors })
    }
}
