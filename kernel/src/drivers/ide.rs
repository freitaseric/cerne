//! IDE/ATA disks with programmed I/O and 28-bit addressing (up to 128 GiB).
//! Simple and widely emulated, but slow: the CPU moves every word itself.
use super::{BlockDevice, Device, DeviceId, DeviceInfo, Driver, Probe, SECTOR};
use crate::arch::{inb, inw, outb, outw};
use crate::sync::Mutex;
use crate::{log, sched};
use abi::Errno;
use alloc::sync::Arc;

const READ: u8 = 0x20;
const WRITE: u8 = 0x30;
const FLUSH: u8 = 0xE7;
const IDENTIFY: u8 = 0xEC;
const BUSY: u8 = 0x80;
const FAULT: u8 = 0x20;
const DATA_READY: u8 = 0x08;
const ERROR: u8 = 0x01;
const TIMEOUT_MS: u64 = 10_000;

#[derive(Clone, Copy)]
struct Channel {
    io: u16,
    control: u16,
}

impl Channel {
    fn status(&self) -> u8 {
        unsafe { inb(self.control) }
    }
    /// Status is valid 400 ns after a command or drive change: about four reads.
    fn settle(&self) {
        for _ in 0..4 {
            self.status();
        }
    }
    /// Wait until the drive is idle or, with `data`, ready to move a sector.
    fn wait(&self, data: bool) -> Result<(), Errno> {
        self.settle();
        let start = sched::uptime_ms();
        let mut polls = 0u32;
        loop {
            let s = self.status();
            if s & BUSY == 0 {
                if s & (ERROR | FAULT) != 0 {
                    return Err(Errno::Io);
                }
                if !data || s & DATA_READY != 0 {
                    return Ok(());
                }
            }
            if sched::uptime_ms() - start > TIMEOUT_MS {
                return Err(Errno::Io);
            }
            // Fast operations finish within a few polls; let others run during
            // slow ones.
            polls += 1;
            if polls > 1000 {
                sched::yield_now();
            }
        }
    }
    fn command(&self, slave: bool, lba: u32, count: u8, command: u8) -> Result<(), Errno> {
        self.wait(false).or(Ok(()))?; // an old error does not matter here
        unsafe {
            outb(self.io + 6, 0xE0 | (slave as u8) << 4 | (lba >> 24) as u8 & 0x0F);
            self.settle();
            outb(self.io + 2, count);
            outb(self.io + 3, lba as u8);
            outb(self.io + 4, (lba >> 8) as u8);
            outb(self.io + 5, (lba >> 16) as u8);
            outb(self.io + 7, command);
        }
        Ok(())
    }
    fn identify(&self, slave: bool) -> Option<[u16; 256]> {
        unsafe {
            outb(self.io + 6, 0xE0 | (slave as u8) << 4);
            self.settle();
            if matches!(self.status(), 0 | 0xFF) {
                return None; // nothing attached
            }
        }
        self.command(slave, 0, 0, IDENTIFY).ok()?;
        if self.status() == 0 {
            return None;
        }
        self.wait(true).ok()?; // CD drives report an error here
        Some(core::array::from_fn(|_| unsafe { inw(self.io) }))
    }
}

struct Disk {
    /// Both drives of a channel share its registers.
    channel: Arc<Mutex<Channel>>,
    slave: bool,
    sectors: u32,
}

impl Disk {
    /// (first sector, length) as the drive wants them, if in range
    fn check(&self, sector: u64, len: usize) -> Result<u32, Errno> {
        let end = sector.checked_add((len / SECTOR) as u64).ok_or(Errno::Invalid)?;
        if len % SECTOR != 0 || end > self.sectors as u64 {
            return Err(Errno::Invalid);
        }
        Ok(sector as u32)
    }
}

impl BlockDevice for Disk {
    fn sectors(&self) -> u64 {
        self.sectors as u64
    }
    fn read(&self, sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
        let mut lba = self.check(sector, buf.len())?;
        let ch = self.channel.lock();
        for run in buf.chunks_mut(128 * SECTOR) {
            let count = run.len() / SECTOR;
            ch.command(self.slave, lba, count as u8, READ)?;
            for s in run.chunks_mut(SECTOR) {
                ch.wait(true)?;
                for w in s.chunks_mut(2) {
                    w.copy_from_slice(&unsafe { inw(ch.io) }.to_le_bytes());
                }
            }
            lba += count as u32;
        }
        Ok(())
    }
    fn write(&self, sector: u64, data: &[u8]) -> Result<(), Errno> {
        let mut lba = self.check(sector, data.len())?;
        let ch = self.channel.lock();
        for run in data.chunks(128 * SECTOR) {
            let count = run.len() / SECTOR;
            ch.command(self.slave, lba, count as u8, WRITE)?;
            for s in run.chunks(SECTOR) {
                ch.wait(true)?;
                for w in s.chunks(2) {
                    unsafe { outw(ch.io, u16::from_le_bytes([w[0], w[1]])) };
                }
            }
            ch.wait(false)?;
            lba += count as u32;
        }
        Ok(())
    }
    fn flush(&self) -> Result<(), Errno> {
        let ch = self.channel.lock();
        ch.command(self.slave, 0, 0, FLUSH)?;
        ch.wait(false)
    }
}

pub struct IdeDriver;
impl Driver for IdeDriver {
    fn name(&self) -> &'static str {
        "ide"
    }
    fn matches(&self, info: &DeviceInfo) -> bool {
        matches!(info.id, DeviceId::Pci { class: 1, subclass: 1, .. })
    }
    fn probe(&self, info: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
        let DeviceId::Pci { interface, .. } = info.id else { return Err(Errno::Invalid) };
        for (n, legacy) in [(0x1F0, 0x3F6), (0x170, 0x376)].into_iter().enumerate() {
            // A channel sits at the traditional ports unless its bit says it is
            // in native mode; then the BARs have the addresses.
            let (io, control) = match interface & (1 << (2 * n)) {
                0 => legacy,
                _ => (info.bars[2 * n], info.bars[2 * n + 1].saturating_add(2)),
            };
            if io == 0 {
                continue;
            }
            ctx.claim_ports(io..io + 8)?;
            ctx.claim_ports(control..control + 1)?;
            unsafe { outb(control, 2) }; // we poll: no interrupts please
            let ch = Channel { io, control };
            let shared = Arc::new(Mutex::new(ch));
            for slave in [false, true] {
                let Some(id) = ch.identify(slave) else { continue };
                let sectors = id[60] as u32 | (id[61] as u32) << 16;
                if sectors == 0 {
                    continue;
                }
                let name = ["disk0", "disk1", "disk2", "disk3"][n * 2 + slave as usize];
                log!("{name}: {} MiB", sectors as u64 * SECTOR as u64 >> 20);
                ctx.add_device(name, Device::Block(Arc::new(Disk { channel: shared.clone(), slave, sectors })));
            }
        }
        Ok(())
    }
}
