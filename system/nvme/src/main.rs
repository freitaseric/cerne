//! Driver for NVMe disks, such as the SSDs on M.2 cards. Each namespace with
//! sectors of 512 bytes is a disk. docs/drivers.md explains the surroundings.
//!
//! One command runs at a time. When the controller does not answer or reports a
//! fatal error, this process ends: the next instance resets the controller.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use user::driver::{serve_disks, Device, Disks, Dma, Registers};
use user::*;

entry!(main);

// Registers
const CAPABILITIES: usize = 0x00;
const VERSION: usize = 0x08;
const CONFIGURATION: usize = 0x14;
const STATUS: usize = 0x1C;
const ADMIN_SIZES: usize = 0x24;
const ADMIN_SUBMISSIONS: usize = 0x28;
const ADMIN_COMPLETIONS: usize = 0x30;
const DOORBELLS: usize = 0x1000;
/// Bits of CONFIGURATION. Everything that is 0 is right for us: pages of 4 KiB,
/// the command set for ordinary disks.
const ENABLE: u32 = 1;
const SHUTDOWN: u32 = 3 << 14;
/// 64 and 16 bytes, as powers of two
const ENTRY_SIZES: u32 = 6 << 16 | 4 << 20;
/// Bits of STATUS. A controller that is gone reads as all ones, which is FATAL.
const READY: u32 = 1;
const FATAL: u32 = 2;
const IS_SHUT_DOWN: u32 = 3 << 2;
/// What to write to SHUTDOWN for an orderly one, and what IS_SHUT_DOWN is then
const SHUT_DOWN: u32 = 1 << 14;
const DOWN: u32 = 2 << 2;

// Commands for the administration queue
const CREATE_SUBMISSIONS: u32 = 1;
const CREATE_COMPLETIONS: u32 = 5;
const IDENTIFY: u32 = 6;
const SET_FEATURES: u32 = 9;
// Commands for a namespace
const FLUSH: u32 = 0;
const WRITE: u32 = 1;
const READ: u32 = 2;

/// What `IDENTIFY` asks for
const NAMESPACE: u32 = 0;
const CONTROLLER: u32 = 1;
const NAMESPACE_LIST: u32 = 2;

const PAGE: usize = 4096;
const SECTOR: usize = 512;
/// Where things are in the DMA memory. Each queue has a page for commands and
/// one for completions.
const QUEUES: usize = 0;
const PAGE_LIST: usize = 4 * PAGE;
const DATA: usize = 5 * PAGE;
/// Entries in a queue, unless the controller wants fewer
const DEPTH: u32 = 16;
/// Below the kernel's own limit, so that we can say what happened.
const TIMEOUT_MS: u64 = 12_000;
/// Attempts, for errors that the controller calls temporary
const ATTEMPTS: u32 = 5;

/// A pair of queues. With one command at a time, commands and completions are
/// always at the same position.
#[derive(Clone, Copy, Default)]
struct Queue {
    at: u32,
    /// How often `at` went around. The controller marks its entries with the
    /// lowest bit of this, inverted, so that new ones differ from old ones.
    rounds: u32,
}
const ADMIN: usize = 0;
const IO: usize = 1;

struct Controller {
    registers: Registers,
    dma: Dma,
    queues: [Queue; 2],
    depth: u32,
    doorbell_size: usize,
    commands: u16,
    /// Largest transfer, in bytes
    limit: usize,
    /// (id, sectors) of each unit. The sectors are 0 if we cannot use it.
    namespaces: Vec<(u32, u64)>,
}

fn main(args: &str) -> i64 {
    let device = Device::new(args);
    let controller = Controller::start(device.registers(0).unwrap());
    serve_disks(&device, controller)
}

impl Controller {
    fn start(r: Registers) -> Self {
        let capabilities = r.read64(CAPABILITIES);
        assert!(capabilities != !0, "the controller does not respond");
        assert!(capabilities >> 48 & 15 == 0, "the controller does not support pages of 4 KiB");
        assert!(capabilities >> 37 & 1 != 0, "the controller is not for disks");
        // How long it may take to start or stop, in its own words
        let patience = ((capabilities >> 24 & 0xFF) + 1) * 500;
        let wait = |done: fn(u32) -> bool| {
            let start = uptime_ms();
            while !done(r.read32(STATUS)) {
                if uptime_ms() - start > patience {
                    return false;
                }
                sleep_ms(1);
            }
            true
        };

        // Stop what the firmware or an earlier instance has left. A controller
        // that is still starting must not be stopped before it is ready.
        let configuration = r.read32(CONFIGURATION);
        if configuration & ENABLE != 0 {
            wait(|s| s & (READY | FATAL | IS_SHUT_DOWN) != 0);
        }
        r.write32(CONFIGURATION, configuration & !(ENABLE | SHUTDOWN));
        assert!(wait(|s| s & READY == 0), "the controller does not stop");

        let dma = Dma::new(DATA / PAGE + MAX_MESSAGE / PAGE).unwrap();
        for i in 1..MAX_MESSAGE / PAGE {
            dma.write(PAGE_LIST + 8 * (i - 1), dma.address(DATA + i * PAGE));
        }
        let depth = DEPTH.min((capabilities as u32 & 0xFFFF) + 1);
        r.write32(ADMIN_SIZES, (depth - 1) << 16 | (depth - 1));
        r.write64(ADMIN_SUBMISSIONS, dma.address(QUEUES));
        r.write64(ADMIN_COMPLETIONS, dma.address(QUEUES + PAGE));
        r.write32(CONFIGURATION, ENTRY_SIZES);
        r.write32(CONFIGURATION, ENTRY_SIZES | ENABLE);
        let started = wait(|s| s & (READY | FATAL) != 0);
        assert!(started && r.read32(STATUS) & FATAL == 0, "the controller does not start");

        let mut c = Self {
            registers: r,
            dma,
            queues: [Queue::default(); 2],
            depth,
            doorbell_size: 4 << (capabilities >> 32 & 15),
            commands: 0,
            limit: MAX_MESSAGE,
            namespaces: Vec::new(),
        };
        c.identify(CONTROLLER, 0).expect("identifying the controller");
        // In pages, as a power of two; 0 for no limit
        if let n @ 1..4 = c.dma.read::<u8>(DATA + 77) {
            c.limit = PAGE << n;
        }
        let count: u32 = c.dma.read(DATA + 516);
        c.create_queue().expect("creating a queue");
        c.find_namespaces(count);
        c
    }

    fn create_queue(&mut self) -> Result<()> {
        // Ask for one pair of queues. If this fails, we may still have it.
        let _ = self.run(ADMIN, [SET_FEATURES, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0]);
        let size = (self.depth - 1) << 16 | IO as u32;
        let at = QUEUES + IO * 2 * PAGE;
        // Contiguous; completions with interrupts, number 0; commands for queue 1
        self.run(ADMIN, command(CREATE_COMPLETIONS, 0, self.dma.address(at + PAGE), 0, [size, 1 | 2, 0]))?;
        self.run(ADMIN, command(CREATE_SUBMISSIONS, 0, self.dma.address(at), 0, [size, 1 | (IO as u32) << 16, 0]))
    }

    fn find_namespaces(&mut self, count: u32) {
        // The list came with version 1.1. Before, they were numbered from 1.
        let ids: Vec<u32> = if self.registers.read32(VERSION) >= 0x1_0100 && self.identify(NAMESPACE_LIST, 0).is_ok() {
            (0..PAGE / 4).map(|i| self.dma.read(DATA + 4 * i)).take_while(|&id| id != 0).collect()
        } else {
            (1..=count.min(PAGE as u32 / 4)).collect()
        };
        if ids.len() > block::UNITS as usize {
            println!("nvme: {} namespaces; only the first {} are used", ids.len(), block::UNITS);
        }
        // Each keeps its place, usable or not. If an error here moved the others,
        // a new instance would write to the wrong one.
        for id in ids.into_iter().take(block::UNITS as usize) {
            let sectors = if self.identify(NAMESPACE, id).is_ok() { self.size(id) } else { 0 };
            self.namespaces.push((id, sectors));
        }
    }
    /// The size of a namespace from its description at DATA, or 0
    fn size(&self, id: u32) -> u64 {
        let selected: u8 = self.dma.read(DATA + 26);
        let format: u32 = self.dma.read(DATA + 128 + 4 * (selected & 15 | selected >> 1 & 0x30) as usize);
        let (metadata, shift) = (format & 0xFFFF, format >> 16 & 0xFF);
        let sectors = self.dma.read(DATA);
        // shortcut: no 4096-byte sectors, until abi::block can say that a disk has
        // them. Writing only a part of one is not safe.
        if sectors != 0 && (shift != 9 || metadata != 0) {
            println!("nvme: namespace {id} is not used: its sectors have 2^{shift} + {metadata} bytes, not 512");
            return 0;
        }
        sectors
    }

    /// The answer, one page, is then at DATA.
    fn identify(&mut self, what: u32, namespace: u32) -> Result<()> {
        self.run(ADMIN, command(IDENTIFY, namespace, self.dma.address(DATA), 0, [what, 0, 0]))
    }

    /// Transfer `len` bytes between DATA and a disk.
    fn transfer(&mut self, op: u32, unit: usize, sector: u64, len: usize) -> Result<()> {
        let second = match len.div_ceil(PAGE) {
            1 => 0,
            2 => self.dma.address(DATA + PAGE),
            _ => self.dma.address(PAGE_LIST),
        };
        let place = [sector as u32, (sector >> 32) as u32, (len / SECTOR - 1) as u32];
        self.run(IO, command(op, self.namespace(unit)?, self.dma.address(DATA), second, place))
    }
    fn namespace(&self, unit: usize) -> Result<u32> {
        self.namespaces.get(unit).filter(|n| n.1 != 0).map(|n| n.0).ok_or(Errno::NotFound)
    }

    fn run(&mut self, queue: usize, command: [u32; 16]) -> Result<()> {
        for attempt in 1.. {
            let status = self.run_once(queue, command);
            if status == 0 {
                return Ok(());
            }
            let is_final = status & 1 << 14 != 0;
            if is_final || attempt == ATTEMPTS {
                println!("nvme: command {:#x} failed with status {status:#x}", command[0]);
                break;
            }
            sleep_ms(100);
        }
        Err(Errno::Io)
    }

    /// Returns the status, 0 for success.
    fn run_once(&mut self, queue: usize, mut command: [u32; 16]) -> u32 {
        let r = self.registers;
        let base = QUEUES + queue * 2 * PAGE;
        let q = &mut self.queues[queue];
        let (at, mark) = (q.at, !q.rounds & 1);
        q.at = (at + 1) % self.depth;
        q.rounds += (q.at == 0) as u32;
        self.commands = self.commands.wrapping_add(1);
        command[0] |= (self.commands as u32) << 16;
        self.dma.write(base + 64 * at as usize, command);
        let doorbell = DOORBELLS + 2 * queue * self.doorbell_size;
        r.write32(doorbell, q.at);

        let start = uptime_ms();
        loop {
            let end: u32 = self.dma.read(base + PAGE + 16 * at as usize + 12);
            if end >> 16 & 1 == mark {
                assert!(end as u16 == self.commands, "an answer to another command");
                r.write32(doorbell + self.doorbell_size, q.at);
                return end >> 17;
            }
            // The time limit makes a lost interrupt slow, not fatal.
            if wait_interrupt(DRIVER_FD, 10).is_err() {
                assert!(r.read32(STATUS) & FATAL == 0, "the controller has failed");
                assert!(uptime_ms() - start < TIMEOUT_MS, "no answer to command {:#x}", command[0]);
            }
        }
    }
}

fn command(op: u32, namespace: u32, data: u64, second: u64, args: [u32; 3]) -> [u32; 16] {
    let [a, b, c] = args;
    let (low, high) = (|v: u64| v as u32, |v: u64| (v >> 32) as u32);
    [op, namespace, 0, 0, 0, 0, low(data), high(data), low(second), high(second), a, b, c, 0, 0, 0]
}

impl Disks for Controller {
    fn info(&mut self, unit: usize) -> (u64, bool) {
        (self.namespaces.get(unit).map_or(0, |n| n.1), false)
    }
    fn read(&mut self, unit: usize, sector: u64, out: &mut [u8]) -> Result<()> {
        let limit = self.limit;
        for (i, part) in out.chunks_mut(limit).enumerate() {
            self.transfer(READ, unit, sector + (i * limit / SECTOR) as u64, part.len())?;
            self.dma.load(DATA, part);
        }
        Ok(())
    }
    fn write(&mut self, unit: usize, sector: u64, data: &[u8]) -> Result<()> {
        let limit = self.limit;
        for (i, part) in data.chunks(limit).enumerate() {
            self.dma.store(DATA, part);
            self.transfer(WRITE, unit, sector + (i * limit / SECTOR) as u64, part.len())?;
        }
        Ok(())
    }
    fn flush(&mut self, unit: usize) -> Result<()> {
        let namespace = self.namespace(unit)?;
        self.run(IO, command(FLUSH, namespace, 0, 0, [0; 3]))
    }
    fn stop(&mut self) -> Result<()> {
        let r = self.registers;
        let mut result = Ok(());
        if r.read32(STATUS) & IS_SHUT_DOWN == 0 {
            for unit in 0..self.namespaces.len() {
                if self.namespaces[unit].1 != 0 {
                    result = result.and(self.flush(unit));
                }
            }
            // Without this, the disk counts an unsafe shutdown and may need
            // longer to start the next time.
            r.write32(CONFIGURATION, r.read32(CONFIGURATION) & !SHUTDOWN | SHUT_DOWN);
        }
        let start = uptime_ms();
        while r.read32(STATUS) & IS_SHUT_DOWN != DOWN {
            if uptime_ms() - start > TIMEOUT_MS {
                return Err(Errno::TimedOut);
            }
            sleep_ms(1);
        }
        result
    }
}
