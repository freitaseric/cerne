//! PCI bus: finds devices, and controls what one that is driven by a process may
//! do. Uses the configuration ports 0xCF8/0xCFC.
use super::{DeviceId, DeviceInfo};
use crate::arch::{inl, interrupts, outl};
use crate::mm::{paging, shared::SharedMemory};
use crate::sync::{IrqGuard, SpinLock};
use abi::Errno;
use alloc::{format, sync::Arc, vec::Vec};

/// The two ports are used as a pair.
static CONFIG: SpinLock<()> = SpinLock::new(());

/// Where a device is on the bus. Registers are numbered in bytes and accessed
/// 4 bytes at a time.
#[derive(Clone, Copy, Debug)]
pub struct Address {
    bus: u32,
    slot: u32,
    function: u32,
}

/// Command register; the status register is in its upper half.
const COMMAND: u32 = 0x04;
const PORTS_ON: u32 = 1;
const MEMORY_ON: u32 = 1 << 1;
/// The device may access memory by itself: DMA, and interrupts by message.
const BUS_MASTER: u32 = 1 << 2;
const LINE_OFF: u32 = 1 << 10;
const BARS: u32 = 0x10;

impl Address {
    fn select(self, reg: u32) {
        unsafe { outl(0xCF8, 1 << 31 | self.bus << 16 | self.slot << 11 | self.function << 8 | reg) }
    }
    fn read(self, reg: u32) -> u32 {
        let _pair = CONFIG.lock();
        self.select(reg);
        unsafe { inl(0xCFC) }
    }
    fn write(self, reg: u32, v: u32) {
        let _pair = CONFIG.lock();
        self.select(reg);
        unsafe { outl(0xCFC, v) }
    }
    fn set_command(self, clear: u32, set: u32) {
        let _irq = IrqGuard::new();
        // Zeros leave the status register alone.
        self.write(COMMAND, self.read(COMMAND) & 0xFFFF & !clear | set);
        // Reading the answer waits for everything the device has sent before.
        self.read(COMMAND);
    }
    fn capability(self, id: u8) -> Option<u32> {
        if self.read(COMMAND) & 1 << 20 == 0 {
            return None;
        }
        let mut at = self.read(0x34) & 0xFC;
        for _ in 0..48 {
            if at == 0 {
                break;
            }
            let v = self.read(at);
            if v as u8 == id {
                return Some(at);
            }
            at = v >> 8 & 0xFC;
        }
        None
    }
    /// The device's blocks of registers in memory, as (BAR, address, size).
    fn memory_bars(self) -> Vec<(u32, u64, u64)> {
        // While its size is measured, a BAR has a wrong address, so the device
        // must not react to any.
        let _irq = IrqGuard::new();
        let command = self.read(COMMAND) & 0xFFFF;
        self.write(COMMAND, command & !(PORTS_ON | MEMORY_ON));
        let measure = |reg| {
            let old = self.read(reg);
            self.write(reg, !0);
            let mask = self.read(reg);
            self.write(reg, old);
            (old as u64, mask as u64)
        };
        let mut found = Vec::new();
        let mut i = 0;
        while i < 6 {
            let reg = BARS + 4 * i;
            let (mut address, mut mask) = measure(reg);
            let (is_memory, wide) = (address & 1 == 0, address & 7 == 4 && i < 5);
            if wide {
                let (high, high_mask) = measure(reg + 4);
                address |= high << 32;
                mask |= high_mask << 32;
            } else {
                mask |= 0xFFFF_FFFF << 32;
            }
            // The bits that cannot be changed give the size.
            if is_memory && address & !15 != 0 && mask & !15 != 0 {
                found.push((i, address & !15, !(mask & !15) + 1));
            }
            i += if wide { 2 } else { 1 };
        }
        self.write(COMMAND, command);
        found
    }
}

/// How a device interrupts.
enum Signal {
    /// MSI, configured in the capability at this position
    Message(u32),
    /// MSI-X: its capability, and where its first table entry is mapped
    Table(u32, u64),
    /// Old and shared: a line of the PIC
    Line,
}

/// A device that is driven by a process.
///
/// Without an IOMMU, a device with DMA can write anywhere. So its access to
/// memory is off unless an instance of the driver runs, and a page whose address
/// was given out is not freed while it is on.
pub struct Function {
    address: Address,
    signal: Signal,
    pub irq: u8,
    /// Kept until `quiet`, no matter what the driver does with its descriptors
    pinned: SpinLock<Vec<Arc<SharedMemory>>>,
}

impl Function {
    /// Take over a device, leaving it quiet. `message` is the interrupt to use if
    /// the device can send messages, `line` what the firmware has chosen if not.
    /// Also returns its registers, as `Address::memory_bars`.
    pub fn new(address: Address, message: u8, line: u8) -> Result<(Self, Vec<(u32, u64, u64)>), Errno> {
        // The firmware may have left it running.
        address.set_command(BUS_MASTER, LINE_OFF);
        if address.read(0x0C) >> 16 & 0x7F != 0 {
            return Err(Errno::Invalid); // a bridge
        }
        let bars = address.memory_bars();
        address.set_command(0, MEMORY_ON);
        let (signal, irq) = if let Some(at) = address.capability(5) {
            (Signal::Message(at), message)
        } else if let Some(at) = address.capability(0x11) {
            let table = address.read(at + 4);
            let bar = bars.iter().find(|b| b.0 == table & 7).ok_or(Errno::Invalid)?;
            let entry = bar.1 + (table & !7) as u64;
            (Signal::Table(at, paging::map_device(entry & !0xFFF)? + (entry & 0xFFF)), message)
        } else if (1..16).contains(&line) {
            (Signal::Line, line)
        } else {
            return Err(Errno::NotFound);
        };
        let function = Self { address, signal, irq, pinned: SpinLock::new(Vec::new()) };
        function.quiet();
        Ok((function, bars))
    }

    /// Let it interrupt, for a new instance of the driver. Messages also need the
    /// bus, so they begin with the first `dma_address`.
    pub fn listen(&self) {
        let (to, data) = interrupts::message(self.irq);
        let a = self.address;
        match self.signal {
            Signal::Message(at) => {
                let control = a.read(at);
                a.write(at + 4, to);
                if control & 1 << 23 != 0 {
                    a.write(at + 8, 0);
                    a.write(at + 12, data);
                } else {
                    a.write(at + 8, data);
                }
                a.write(at, control & !(7 << 20) | 1 << 16); // on, with one message
            }
            Signal::Table(at, entry) => {
                for (i, v) in [to, 0, data, 0].into_iter().enumerate() {
                    unsafe { (entry as *mut u32).add(i).write_volatile(v) };
                }
                a.write(at, a.read(at) & !(1 << 30) | 1 << 31);
            }
            Signal::Line => a.set_command(LINE_OFF, 0),
        }
    }

    /// Where a page of `memory` is, for the device. The first call turns on its
    /// access to memory.
    pub fn dma_address(&self, memory: &Arc<SharedMemory>, page: u64) -> Result<u64, Errno> {
        if !memory.is_ram() || page >= memory.pages() as u64 {
            return Err(Errno::Invalid);
        }
        let first = {
            let mut pinned = self.pinned.lock();
            let first = pinned.is_empty();
            if !pinned.iter().any(|m| Arc::ptr_eq(m, memory)) {
                pinned.push(memory.clone());
            }
            first
        };
        if first {
            self.address.set_command(0, BUS_MASTER);
        }
        Ok(memory.page(page as usize))
    }

    /// The driver has ended: stop all access to memory, and only then let go of
    /// the pages the device knew about.
    pub fn quiet(&self) {
        self.address.set_command(BUS_MASTER, LINE_OFF);
        match self.signal {
            Signal::Message(at) => self.address.write(at, self.address.read(at) & !(1 << 16)),
            Signal::Table(at, _) => self.address.write(at, self.address.read(at) & !(1 << 31)),
            Signal::Line => {}
        }
        let pinned = core::mem::take(&mut *self.pinned.lock());
        drop(pinned); // outside the lock
    }
}

pub fn scan(mut found: impl FnMut(DeviceInfo)) {
    for bus in 0..256 {
        for slot in 0..32 {
            let mut functions = 1;
            let mut f = 0;
            while f < functions {
                let address = Address { bus, slot, function: f };
                let id = address.read(0);
                if id & 0xFFFF != 0xFFFF {
                    let header = address.read(0x0C) >> 16;
                    if f == 0 && header & 0x80 != 0 {
                        functions = 8;
                    }
                    let class = address.read(0x08);
                    let (mut bars, mut memory) = ([0; 6], [0; 6]);
                    if header & 0x7F == 0 {
                        let mut i = 0;
                        while i < 6 {
                            let bar = |i: usize| address.read(BARS + 4 * i as u32);
                            let v = bar(i);
                            let wide = v & 7 == 4; // 64 bits, in two registers
                            if v & 1 != 0 {
                                bars[i] = (v & 0xFFFC) as u16;
                            } else if !wide || i == 5 || bar(i + 1) == 0 {
                                memory[i] = (v & !15) as u64;
                            }
                            i += if wide { 2 } else { 1 };
                        }
                    }
                    found(DeviceInfo {
                        id: DeviceId::Pci {
                            address,
                            vendor: id as u16,
                            device: (id >> 16) as u16,
                            class: (class >> 24) as u8,
                            subclass: (class >> 16) as u8,
                            interface: (class >> 8) as u8,
                        },
                        location: format!("pci {bus:02x}:{slot:02x}.{f}"),
                        bars,
                        memory,
                        irq: address.read(0x3C) as u8,
                    });
                }
                f += 1;
            }
        }
    }
}
