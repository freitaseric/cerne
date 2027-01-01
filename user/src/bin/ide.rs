//! Driver for IDE/ATA disks (programmed I/O, 28-bit addressing, so up to
//! 128 GiB) and for reading discs in ATAPI CD drives.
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
    /// None for a CD drive
    sectors: Option<u64>,
}

const IDENTIFY_PACKET: u8 = 0xA1;
const PACKET: u8 = 0xA0;
/// CD blocks hold this many bytes.
const CD_BLOCK: usize = 2048;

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
            Ok(Answer::Info(sectors, cd)) => m.args = [sectors, cd as u64, 0],
            Ok(Answer::Data(n)) => m.len = n as u64,
            Err(e) => m.op = e as u32,
        }
        // An error only means that the kernel has stopped waiting.
        let _ = reply(DRIVER_FD, token, &m);
    }
}

enum Answer {
    Value(u64),
    Info(u64, bool),
    Data(usize),
}

fn serve(disks: &[Option<Disk>], m: &Message, buf: &mut [u8], chaos: bool) -> Result<Answer> {
    let [unit, sector, count] = m.args;
    let disk = disks.get(unit as usize).copied().flatten();
    if m.op == block::INFO {
        return Ok(match disk {
            None => Answer::Info(0, false),
            Some(Disk { sectors: Some(n), .. }) => Answer::Info(n, false),
            Some(d) => Answer::Info(d.disc_size().unwrap_or(0), true),
        });
    }
    let disk = disk.ok_or(Errno::NotFound)?;
    let ch = disk.channel;
    let Some(sectors) = disk.sectors else {
        let len = count as usize * SECTOR;
        if m.op != block::READ || count == 0 || len > buf.len() {
            return Err(Errno::Invalid);
        }
        return disk.read_disc(sector, &mut buf[..len]).map(|_| Answer::Data(len));
    };
    if m.op == block::FLUSH {
        ch.command(disk.slave, 0, 0, FLUSH)?;
        return ch.wait(false).map(|_| Answer::Value(0));
    }
    let len = count as usize * SECTOR;
    let end = sector.checked_add(count).ok_or(Errno::Invalid)?;
    if count == 0 || count > 128 || len > buf.len() || end > sectors {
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
        // CD drives leave a signature after a reset, and their status stays 0
        // until the first command. Otherwise, 0 and 0xFF mean no drive.
        let is_cd = || (inb(self.io + 4), inb(self.io + 5)) == (0x14, 0xEB);
        if self.status() == 0xFF || self.status() == 0 && !is_cd() {
            return None;
        }
        self.command(slave, 0, 0, IDENTIFY).ok()?;
        self.settle();
        if self.status() == 0 {
            return None;
        }
        if self.wait(true).is_err() {
            // CD drives refuse this command.
            if !is_cd() {
                return None;
            }
            self.command(slave, 0, 0, IDENTIFY_PACKET).ok()?;
            self.wait(true).ok()?;
            read_words(self.io, &mut [0; SECTOR]);
            return Some(Disk { channel: self, slave, sectors: None });
        }
        let mut id = [0; SECTOR];
        read_words(self.io, &mut id);
        let sectors = u32::from_le_bytes(id[120..124].try_into().unwrap()) as u64;
        (sectors > 0).then_some(Disk { channel: self, slave, sectors: Some(sectors) })
    }
}

impl Disk {
    /// Send a command packet to a CD drive and fill `out` with its answer.
    fn packet(&self, command: [u8; 12], out: &mut [u8]) -> Result<()> {
        let ch = self.channel;
        let _ = ch.wait(false);
        outb(ch.io + 6, 0xA0 | (self.slave as u8) << 4);
        ch.settle();
        outb(ch.io + 1, 0); // data through the data port
        outb(ch.io + 4, CD_BLOCK as u8);
        outb(ch.io + 5, (CD_BLOCK >> 8) as u8);
        outb(ch.io + 7, PACKET);
        ch.wait(true)?;
        write_words(ch.io, &command);
        let mut done = 0;
        loop {
            ch.wait(false)?;
            if ch.status() & DATA_READY == 0 {
                return if done == out.len() { Ok(()) } else { Err(Errno::Io) };
            }
            // The drive decides how much comes at once.
            let n = u16::from_le_bytes([inb(ch.io + 4), inb(ch.io + 5)]) as usize;
            if n == 0 || n % 2 != 0 || n > out.len() - done {
                ch.reset(); // out of step: start over with a clean state
                return Err(Errno::Io);
            }
            read_words(ch.io, &mut out[done..done + n]);
            done += n;
        }
    }
    /// Like `packet`. After a change of disc, drives refuse a few commands
    /// until they have been asked why.
    fn insist(&self, command: [u8; 12], out: &mut [u8]) -> Result<()> {
        for _ in 0..4 {
            if self.packet(command, out).is_ok() {
                return Ok(());
            }
            let _ = self.packet([3, 0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0], &mut [0; 18]);
        }
        Err(Errno::Io)
    }
    /// In sectors of 512 bytes. Fails without a disc.
    fn disc_size(&self) -> Result<u64> {
        let mut r = [0; 8];
        self.insist([0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut r)?;
        let last = u32::from_be_bytes([r[0], r[1], r[2], r[3]]) as u64;
        if u32::from_be_bytes([r[4], r[5], r[6], r[7]]) != CD_BLOCK as u32 {
            return Err(Errno::Io); // an audio disc
        }
        Ok((last + 1) * (CD_BLOCK / SECTOR) as u64)
    }
    fn read_disc(&self, sector: u64, out: &mut [u8]) -> Result<()> {
        let start = sector.checked_mul(SECTOR as u64).ok_or(Errno::Invalid)?;
        let mut block = [0; CD_BLOCK];
        let mut done = 0;
        while done < out.len() {
            let at = start + done as u64;
            let lba = u32::try_from(at / CD_BLOCK as u64).map_err(|_| Errno::Invalid)?.to_be_bytes();
            self.insist([0x28, 0, lba[0], lba[1], lba[2], lba[3], 0, 0, 1, 0, 0, 0], &mut block)?;
            let skip = (at % CD_BLOCK as u64) as usize;
            let n = (CD_BLOCK - skip).min(out.len() - done);
            out[done..done + n].copy_from_slice(&block[skip..skip + n]);
            done += n;
        }
        Ok(())
    }
}
