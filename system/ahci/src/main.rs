//! Driver for SATA controllers (AHCI), with disks and CD drives. docs/drivers.md
//! explains the surroundings.
//!
//! One command runs at a time. A disk may refuse one; when something else goes
//! wrong, this process ends, and the next instance resets everything.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use user::driver::{serve_disks, Device, Disks, Dma, Registers};
use user::*;

entry!(main);

// Registers of the controller
const CAPABILITIES: usize = 0x00;
const CONTROL: usize = 0x04;
const PENDING: usize = 0x08;
const PORTS: usize = 0x0C;
const CAPABILITIES_2: usize = 0x24;
const HANDOFF: usize = 0x28;
/// Bits of CONTROL
const RESET: u32 = 1;
const INTERRUPTS_ON: u32 = 1 << 1;
const AHCI_ON: u32 = 1 << 31;
/// Bits of HANDOFF
const FIRMWARE_OWNS: u32 = 1;
const SYSTEM_OWNS: u32 = 1 << 1;
const FIRMWARE_BUSY: u32 = 1 << 4;

// Registers of a port, from 0x100 + 0x80 * port
const LIST: usize = 0x00;
const RECEIVED: usize = 0x08;
const EVENTS: usize = 0x10;
const EVENTS_ON: usize = 0x14;
const COMMAND: usize = 0x18;
/// The drive's status, and its error register in the second byte
const DRIVE: usize = 0x20;
const SIGNATURE: usize = 0x24;
const LINK: usize = 0x28;
const LINK_CONTROL: usize = 0x2C;
const LINK_ERRORS: usize = 0x30;
const ISSUE: usize = 0x38;
/// Bits of EVENTS: the drive has sent its registers, or data is about to come;
/// the drive reports an error; what else can go wrong
const DONE: u32 = 1 | 1 << 1;
const REFUSED: u32 = 1 << 30;
const BROKEN: u32 = 1 << 29 | 1 << 28 | 1 << 27;
/// Bits of COMMAND. Power, and the link awake
const START: u32 = 1;
const POWERED: u32 = 1 << 1 | 1 << 2 | 1 << 28;
const RECEIVE: u32 = 1 << 4;
const RUNNING: u32 = 1 << 15;
/// Bits of DRIVE
const BUSY: u32 = 0x80;
const FAULT: u32 = 0x20;
const DATA_REQUEST: u32 = 0x08;
const ERROR: u32 = 0x01;
const BAD_TRANSFER: u32 = 0x80 << 8;
/// States of LINK
const CONNECTING: u32 = 1;
const CONNECTED: u32 = 3;
/// For LINK_CONTROL: never save power, and reset the link
const AWAKE: u32 = 0x300;
const RESET_LINK: u32 = 1;

// Commands for drives
const IDENTIFY: u8 = 0xEC;
const IDENTIFY_PACKET: u8 = 0xA1;
const PACKET: u8 = 0xA0;
const READ: u8 = 0x25;
const WRITE: u8 = 0x35;
const FLUSH: u8 = 0xEA;
const STANDBY: u8 = 0xE0;

const PAGE: usize = 4096;
/// Where things are in the DMA memory: the data, then a page for each port, with
/// the list of commands (of which we use one), what the drive sends, and the
/// details of the command.
const DATA: usize = 0;
const PORT_PAGES: usize = DATA + MAX_MESSAGE;
const RECEIVED_AT: usize = 0x400;
const DETAILS_AT: usize = 0x500;
const PACKET_AT: usize = DETAILS_AT + 0x40;
const PIECES_AT: usize = DETAILS_AT + 0x80;
/// Below the kernel's own limit, so that we can say what happened.
const TIMEOUT_MS: u64 = 12_000;
/// How long drives may take after a reset, while disks start to turn
const START_MS: u64 = 10_000;

#[derive(Clone, Copy, PartialEq)]
enum Drive {
    None,
    /// Its size in sectors
    Disk(u64),
    Cd,
}

struct Controller {
    registers: Registers,
    dma: Dma,
    /// By port. That is also the unit, so it never changes.
    drives: Vec<Drive>,
}

fn main(args: &str) -> i64 {
    let device = Device::new(args);
    let controller = Controller::start(device.registers(5).unwrap());
    serve_disks(&device, controller)
}

/// Wait until something is done. False if that takes too long.
fn wait(limit_ms: u64, done: impl Fn() -> bool) -> bool {
    let start = uptime_ms();
    while !done() {
        if uptime_ms() - start > limit_ms {
            return false;
        }
        sleep_ms(1);
    }
    true
}

impl Controller {
    fn start(r: Registers) -> Self {
        // The firmware may still be using the controller.
        if r.read32(CAPABILITIES_2) & 1 != 0 {
            r.write32(HANDOFF, r.read32(HANDOFF) | SYSTEM_OWNS);
            let is_ours = || r.read32(HANDOFF) & FIRMWARE_OWNS == 0;
            if !wait(25, is_ours) && r.read32(HANDOFF) & FIRMWARE_BUSY != 0 {
                wait(2000, is_ours);
            }
        }
        // This stops everything. Some controllers forget what the firmware has
        // told them about themselves.
        r.write32(CONTROL, AHCI_ON);
        let (capabilities, ports) = (r.read32(CAPABILITIES), r.read32(PORTS));
        r.write32(CONTROL, AHCI_ON | RESET);
        assert!(wait(1000, || r.read32(CONTROL) & RESET == 0), "the controller cannot be reset");
        r.write32(CONTROL, AHCI_ON);
        r.write32(CAPABILITIES, capabilities);
        r.write32(PORTS, ports);

        let count = 32 - ports.leading_zeros() as usize;
        let dma = Dma::new(PORT_PAGES / PAGE + count).unwrap();
        let mut c = Self { registers: r, dma, drives: alloc::vec![Drive::None; count] };
        let all = || (0..count).filter(|n| ports & 1 << n != 0);
        for n in all() {
            let page = PORT_PAGES + n * PAGE;
            for (register, at) in [(LIST, page), (RECEIVED, page + RECEIVED_AT)] {
                c.set(n, register, c.dma.address(at) as u32);
                c.set(n, register + 4, (c.dma.address(at) >> 32) as u32);
            }
            c.set(n, COMMAND, POWERED | RECEIVE);
            c.set(n, LINK_CONTROL, AWAKE | RESET_LINK);
        }
        sleep_ms(2); // at least 1
        all().for_each(|n| c.set(n, LINK_CONTROL, AWAKE));
        let start = uptime_ms();
        let is_settled = |n| {
            // While this remembers the new connection, DRIVE is not updated.
            c.set(n, LINK_ERRORS, !0);
            let limit = match c.link(n) {
                CONNECTED if c.get(n, DRIVE) & (BUSY | DATA_REQUEST) == 0 => 0,
                CONNECTED => START_MS,
                CONNECTING => 2000,
                _ => 100,
            };
            uptime_ms() - start >= limit
        };
        for n in all() {
            while !is_settled(n) {
                sleep_ms(1);
            }
        }
        r.write32(CONTROL, AHCI_ON | INTERRUPTS_ON);
        for n in all() {
            c.drives[n] = c.identify(n);
        }
        c
    }

    fn get(&self, port: usize, register: usize) -> u32 {
        self.registers.read32(0x100 + 0x80 * port + register)
    }
    fn set(&self, port: usize, register: usize, v: u32) {
        self.registers.write32(0x100 + 0x80 * port + register, v)
    }
    fn link(&self, port: usize) -> u32 {
        self.get(port, LINK) & 15
    }

    fn identify(&mut self, port: usize) -> Drive {
        if self.link(port) != CONNECTED {
            return Drive::None;
        }
        if self.get(port, DRIVE) & (BUSY | DATA_REQUEST) != 0 {
            println!("ahci: the drive at port {port} does not get ready");
            return Drive::None;
        }
        let signature = self.get(port, SIGNATURE);
        let command = match signature {
            0x0000_0101 => IDENTIFY,
            0xEB14_0101 => IDENTIFY_PACKET,
            _ => {
                println!("ahci: port {port} is not used: {signature:#x} is neither a disk nor a CD drive");
                return Drive::None;
            }
        };
        self.set(port, EVENTS_ON, DONE | REFUSED | BROKEN);
        self.set(port, COMMAND, POWERED | RECEIVE | START);
        if self.run(port, details(command, 0, 0), None, 512, false).is_err() {
            return Drive::None;
        }
        if command == IDENTIFY_PACKET {
            return Drive::Cd;
        }
        let word = |n: usize| self.dma.read::<u16>(DATA + 2 * n);
        // shortcut: no 4096-byte sectors, until abi::block can say that a disk
        // has them. Writing only a part of one is not safe.
        if word(106) & 0xD000 == 0x5000 {
            println!("ahci: port {port} is not used: its sectors do not have 512 bytes");
            return Drive::None;
        }
        // Every SATA disk but the very first ones has 48-bit addresses.
        if word(83) & 0xC400 != 0x4400 {
            println!("ahci: port {port} is not used: the disk is too old");
            return Drive::None;
        }
        Drive::Disk(self.dma.read(DATA + 200))
    }

    /// Run a command that transfers `len` bytes between DATA and the drive.
    fn run(&mut self, port: usize, details: [u8; 20], packet: Option<[u8; 12]>, len: usize, is_write: bool) -> Result<()> {
        let page = PORT_PAGES + port * PAGE;
        self.dma.store(page + DETAILS_AT, &[0; PIECES_AT - DETAILS_AT]);
        self.dma.store(page + DETAILS_AT, &details);
        self.dma.store(page + PACKET_AT, &packet.unwrap_or_default());
        let halves = |v: u64| (v as u32, (v >> 32) as u32);
        for (i, at) in (0..len).step_by(PAGE).enumerate() {
            let (low, high) = halves(self.dma.address(DATA + at));
            self.dma.write(page + PIECES_AT + 16 * i, [low, high, 0, (len - at).min(PAGE) as u32 - 1]);
        }
        let (low, high) = halves(self.dma.address(page + DETAILS_AT));
        let flags = (packet.is_some() as u32) << 5 | (is_write as u32) << 6 | (details.len() / 4) as u32;
        self.dma.write(page, [(len.div_ceil(PAGE) as u32) << 16 | flags, 0, low, high]);
        self.set(port, ISSUE, 1);

        let start = uptime_ms();
        loop {
            // Acknowledge first: whatever happens after this interrupts again.
            let events = self.get(port, EVENTS);
            self.set(port, EVENTS, events);
            self.registers.write32(PENDING, 1 << port);
            assert!(events & BROKEN == 0, "port {port}: transfer error {events:#x}");
            let (is_done, drive) = (self.get(port, ISSUE) & 1 == 0, self.get(port, DRIVE));
            if events & REFUSED != 0 || is_done && drive & (ERROR | FAULT) != 0 {
                // A damaged transfer is worth another attempt, which the kernel
                // makes when we are gone.
                assert!(packet.is_some() || drive & BAD_TRANSFER == 0, "port {port}: transfer error");
                if packet.is_none() {
                    println!("ahci: port {port}: command {:#x} failed with status {drive:#x}", details[2]);
                }
                self.recover(port);
                return Err(Errno::Io);
            }
            if is_done {
                return Ok(());
            }
            // The time limit makes a lost interrupt slow, not fatal.
            if wait_interrupt(DRIVER_FD, 10).is_err() {
                assert!(self.link(port) == CONNECTED, "port {port}: the drive is gone");
                assert!(uptime_ms() - start < TIMEOUT_MS, "port {port}: no answer to command {:#x}", details[2]);
            }
        }
    }

    /// After an error, the port stands still until it is started again.
    fn recover(&self, port: usize) {
        self.set(port, COMMAND, POWERED | RECEIVE);
        assert!(wait(500, || self.get(port, COMMAND) & RUNNING == 0), "port {port} does not stop");
        assert!(self.get(port, DRIVE) & (BUSY | DATA_REQUEST) == 0, "port {port}: the drive is stuck");
        self.set(port, LINK_ERRORS, !0);
        self.set(port, EVENTS, !0);
        self.set(port, COMMAND, POWERED | RECEIVE | START);
    }

    fn packet(&mut self, port: usize, packet: [u8; 12], out: &mut [u8]) -> Result<()> {
        // The address field tells how much may come at once.
        self.run(port, details(PACKET, (cd::BLOCK as u64) << 8, 0), Some(packet), out.len(), false)?;
        self.dma.load(DATA, out);
        Ok(())
    }
    /// Is there a disk at this port?
    fn disk(&self, port: usize) -> Result<()> {
        match self.drives.get(port) {
            Some(Drive::Disk(_)) => Ok(()),
            _ => Err(Errno::NotFound),
        }
    }
}

/// A command as it is sent to a drive
fn details(command: u8, sector: u64, count: usize) -> [u8; 20] {
    let [a, b, c, d, e, f, ..] = sector.to_le_bytes();
    let [low, high, ..] = count.to_le_bytes();
    [0x27, 0x80, command, 0, a, b, c, 0x40, d, e, f, 0, low, high, 0, 0, 0, 0, 0, 0]
}

impl Disks for Controller {
    fn info(&mut self, unit: usize) -> (u64, bool) {
        match self.drives.get(unit) {
            Some(&Drive::Disk(sectors)) => (sectors, false),
            Some(Drive::Cd) => (cd::sectors(|p, out| self.packet(unit, p, out)).unwrap_or(0), true),
            _ => (0, false),
        }
    }
    fn read(&mut self, unit: usize, sector: u64, out: &mut [u8]) -> Result<()> {
        if self.drives.get(unit) == Some(&Drive::Cd) {
            return cd::read(|p, out| self.packet(unit, p, out), sector, out);
        }
        self.disk(unit)?;
        self.run(unit, details(READ, sector, out.len() / 512), None, out.len(), false)?;
        self.dma.load(DATA, out);
        Ok(())
    }
    fn write(&mut self, unit: usize, sector: u64, data: &[u8]) -> Result<()> {
        self.disk(unit)?;
        self.dma.store(DATA, data);
        self.run(unit, details(WRITE, sector, data.len() / 512), None, data.len(), true)
    }
    fn flush(&mut self, unit: usize) -> Result<()> {
        self.disk(unit)?;
        self.run(unit, details(FLUSH, 0, 0), None, 0, false)
    }
    fn stop(&mut self) -> Result<()> {
        let mut result = Ok(());
        for unit in 0..self.drives.len() {
            if self.disk(unit).is_ok() {
                result = result.and(self.flush(unit)).and(self.run(unit, details(STANDBY, 0, 0), None, 0, false));
            }
        }
        result
    }
}
