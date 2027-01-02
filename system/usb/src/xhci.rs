//! The controller itself. Offsets and bits are those of the xHCI specification,
//! chapter 5.
use alloc::{vec, vec::Vec};
use usb::layout::{Ring, Trb};
use user::driver::{Dma, Registers};
use user::*;

// Operational registers
const COMMAND: usize = 0x00;
const STATUS: usize = 0x04;
const PAGE_SIZE: usize = 0x08;
const COMMAND_RING: usize = 0x18;
const DEVICES: usize = 0x30;
const CONFIGURE: usize = 0x38;
const PORTS: usize = 0x400;
// Bits of COMMAND
const RUN: u32 = 1;
const RESET: u32 = 1 << 1;
const INTERRUPTS: u32 = 1 << 2;
// Bits of STATUS
const HALTED: u32 = 1;
const BROKEN: u32 = 1 << 2 | 1 << 12;
const EVENTS: u32 = 1 << 3 | 1 << 4;
const NOT_READY: u32 = 1 << 11;
// Bits of COMMAND_RING
const ABORT: u64 = 1 << 2;
const RUNNING: u32 = 1 << 3;
// Runtime registers: the first interrupter, and what it has
const INTERRUPTER: usize = 0x20;
const TABLE_SIZE: usize = 0x08;
const TABLE: usize = 0x10;
const DEQUEUE: usize = 0x18;
// Bits of a port
const CONNECTED: u32 = 1;
const ENABLED: u32 = 1 << 1;
const PORT_RESET: u32 = 1 << 4;
const POWER: u32 = 1 << 9;
const RECONNECTED: u32 = 1 << 17;
/// Written as 1 to acknowledge them
const CHANGES: u32 = 0x7F << 17;
const WARM_RESET: u32 = 1 << 31;
/// To be kept when writing: power, indicators, what wakes the computer
const KEEP: u32 = POWER | 3 << 14 | 7 << 25;

// Types of TRBs
pub const NORMAL: u32 = 1 << 10;
pub const SETUP: u32 = 2 << 10;
pub const DATA: u32 = 3 << 10;
pub const STATUS_STAGE: u32 = 4 << 10;
pub const ENABLE_SLOT: u32 = 9 << 10;
pub const DISABLE_SLOT: u32 = 10 << 10;
pub const ADDRESS_DEVICE: u32 = 11 << 10;
pub const CONFIGURE_ENDPOINTS: u32 = 12 << 10;
pub const EVALUATE_CONTEXT: u32 = 13 << 10;
pub const RESET_ENDPOINT: u32 = 14 << 10;
pub const STOP_ENDPOINT: u32 = 15 << 10;
pub const SET_DEQUEUE: u32 = 16 << 10;
// Types of events
pub const TRANSFER: u32 = 32;
pub const COMMAND_DONE: u32 = 33;
pub const PORT_CHANGED: u32 = 34;

// What is where in `memory`, which begins with the table of devices. Nothing may
// cross a page.
const COMMANDS: usize = 2048;
const EVENT_TABLE: usize = 3072;
const EVENT_RING: usize = 4096;
const EVENT_COUNT: usize = 256;
const INPUT: usize = 2 * 4096;
pub const BUFFER: usize = 3 * 4096;
const SCRATCH_TABLE: usize = 4 * 4096;
const SCRATCH: usize = 5 * 4096;

#[derive(Clone, Copy, Default)]
pub struct Protocol {
    /// USB 3, with links that are trained instead of reset
    pub fast: bool,
    pub slot_type: u32,
}

/// The state of a port of the controller or of a hub
pub struct PortStatus {
    pub connected: bool,
    pub enabled: bool,
    pub resetting: bool,
    /// Something was connected or removed since the last time
    pub reconnected: bool,
    pub speed: u8,
}

pub struct Xhci {
    r: Registers,
    operational: usize,
    interrupter: usize,
    doorbells: usize,
    /// Of one context: 32 or 64 bytes
    context: usize,
    /// For each port, from port 1 on
    pub ports: Vec<Protocol>,
    pub memory: Dma,
    commands: Ring,
    event: usize,
    cycle: bool,
}

fn wait_until(ms: u64, condition: impl Fn() -> bool) -> bool {
    let end = uptime_ms() + ms;
    while !condition() {
        if uptime_ms() > end {
            return false;
        }
        sleep_ms(1);
    }
    true
}

/// Low half first. Not every controller takes 64 bits at once.
fn write64(r: &Registers, at: usize, v: u64) {
    r.write32(at, v as u32);
    r.write32(at + 4, (v >> 32) as u32);
}

/// Ask the firmware to let go of the controller.
fn take_over(r: &Registers, at: usize) {
    const FIRMWARE: u32 = 1 << 16;
    const SYSTEM: u32 = 1 << 24;
    r.write32(at, r.read32(at) | SYSTEM);
    if !wait_until(1000, || r.read32(at) & FIRMWARE == 0) {
        println!("usb: the firmware does not let go of the controller");
        r.write32(at, r.read32(at) & !FIRMWARE | SYSTEM);
    }
    // No more interrupts for the firmware: clear what enables them, and
    // acknowledge those that wait.
    const ENABLE: u32 = 1 | 1 << 4 | 7 << 13;
    r.write32(at + 4, r.read32(at + 4) & !ENABLE | 7 << 29);
}

impl Xhci {
    /// Bring the controller from any state to a fresh start.
    pub fn new(r: Registers) -> Self {
        let operational = r.read32(0) as usize & 0xFF;
        let (sizes, scratch, features) = (r.read32(4), r.read32(8), r.read32(0x10));
        let mut ports = vec![Protocol::default(); (sizes >> 24) as usize];
        let mut at = (features >> 16) as usize * 4;
        for _ in 0..64 {
            if at == 0 {
                break;
            }
            let v = r.read32(at);
            match v as u8 {
                1 => take_over(&r, at),
                2 => {
                    let (range, slot_type) = (r.read32(at + 8) as usize, r.read32(at + 12) & 31);
                    let first = (range & 0xFF).saturating_sub(1);
                    for p in ports.iter_mut().skip(first).take(range >> 8 & 0xFF) {
                        *p = Protocol { fast: v >> 24 >= 3, slot_type };
                    }
                }
                _ => {}
            }
            let next = (v >> 8 & 0xFF) as usize * 4;
            at = if next == 0 { 0 } else { at + next };
        }

        let status = || r.read32(operational + STATUS);
        wait_until(1000, || status() & NOT_READY == 0);
        r.write32(operational + COMMAND, 0);
        wait_until(100, || status() & HALTED != 0);
        r.write32(operational + COMMAND, RESET);
        sleep_ms(1); // some must not be disturbed right away
        let done = wait_until(10_000, || r.read32(operational + COMMAND) & RESET == 0 && status() & NOT_READY == 0);
        assert!(done, "the controller does not reset");

        // Only now may it get memory; see docs/drivers.md.
        assert!(r.read32(operational + PAGE_SIZE) & 1 != 0, "pages of 4 KiB are not supported");
        let scratch = (scratch >> 21 & 31) << 5 | scratch >> 27;
        assert!(scratch <= 512, "{scratch} pages for the controller");
        let memory = Dma::new(SCRATCH / 4096 + scratch as usize).unwrap();
        if scratch > 0 {
            for i in 0..scratch as usize {
                memory.write(SCRATCH_TABLE + 8 * i, memory.address(SCRATCH + 4096 * i));
            }
            memory.write(0, memory.address(SCRATCH_TABLE));
        }
        memory.write(EVENT_TABLE, [memory.address(EVENT_RING), EVENT_COUNT as u64]);
        r.write32(operational + CONFIGURE, sizes & 0xFF); // as many devices as it can
        write64(&r, operational + DEVICES, memory.address(0));
        write64(&r, operational + COMMAND_RING, memory.address(COMMANDS) | 1);
        let interrupter = (r.read32(0x18) & !31) as usize + INTERRUPTER;
        r.write32(interrupter + TABLE_SIZE, 1);
        write64(&r, interrupter + DEQUEUE, memory.address(EVENT_RING));
        write64(&r, interrupter + TABLE, memory.address(EVENT_TABLE));
        r.write32(interrupter, 3);
        r.write32(operational + COMMAND, RUN | INTERRUPTS);
        assert!(wait_until(100, || status() & HALTED == 0), "the controller does not start");

        let doorbells = (r.read32(0x14) & !3) as usize;
        let context = if features & 4 != 0 { 64 } else { 32 };
        let commands = Ring::new(COMMANDS);
        let hc = Self { r, operational, interrupter, doorbells, context, ports, memory, commands, event: 0, cycle: true };
        for n in 1..=hc.ports.len() as u8 {
            if r.read32(hc.port(n)) & POWER == 0 {
                r.write32(hc.port(n), POWER);
            }
        }
        hc
    }

    /// Call this before looking for events, or the next one may not interrupt.
    /// Ends the driver if the controller has failed; the next one resets it.
    pub fn acknowledge(&self) {
        let status = self.r.read32(self.operational + STATUS);
        assert!(status & BROKEN == 0, "the controller has failed: {status:#x}");
        self.r.write32(self.operational + STATUS, EVENTS);
        self.r.write32(self.interrupter, 3);
    }

    pub fn event(&mut self) -> Option<Trb> {
        let at = EVENT_RING + self.event * 16;
        let control: u32 = self.memory.read(at + 12);
        if (control & 1 != 0) != self.cycle {
            return None;
        }
        let [a, b, c]: [u32; 3] = self.memory.read(at);
        self.event += 1;
        if self.event == EVENT_COUNT {
            self.event = 0;
            self.cycle = !self.cycle;
        }
        const HANDLED: u64 = 1 << 3;
        let next = self.memory.address(EVENT_RING + self.event * 16);
        write64(&self.r, self.interrupter + DEQUEUE, next | HANDLED);
        Some([a, b, c, control])
    }

    /// Returns the address by which the command's event will refer to it.
    pub fn command(&mut self, trb: Trb) -> u64 {
        let address = push(&mut self.commands, &self.memory, trb);
        self.r.write32(self.doorbells, 0);
        address
    }
    /// Give up the command that is running. The next one starts the ring again.
    pub fn abort_command(&mut self) {
        let register = self.operational + COMMAND_RING;
        let next = self.commands.position(self.memory.address(COMMANDS));
        write64(&self.r, register, next | ABORT);
        assert!(wait_until(5000, || self.r.read32(register) & RUNNING == 0), "the controller is stuck");
    }
    /// There is something new in the ring of this endpoint.
    pub fn notify(&self, slot: u8, endpoint: u8) {
        self.r.write32(self.doorbells + 4 * slot as usize, endpoint as u32);
    }

    /// Tell the controller where it may describe the device in `slot`.
    pub fn set_device(&self, slot: u8, address: u64) {
        self.memory.write(8 * slot as usize, address);
    }
    /// Fill in what a command says about a device: its slot and some endpoints.
    /// Returns where it is.
    pub fn input(&self, slot: &[u32], endpoints: &[(u8, [u32; 5])]) -> u64 {
        self.memory.store(INPUT, &[0; 4096]);
        let mut add = !slot.is_empty() as u32;
        for (i, &v) in slot.iter().enumerate() {
            self.memory.write(INPUT + self.context + 4 * i, v);
        }
        for &(id, context) in endpoints {
            add |= 1 << id;
            self.memory.write(INPUT + self.context * (id as usize + 1), context);
        }
        self.memory.write(INPUT + 4, add);
        self.memory.address(INPUT)
    }

    fn port(&self, n: u8) -> usize {
        self.operational + PORTS + 16 * (n as usize - 1)
    }
    /// The state of port `n`, from 1 on, whose changes are thereby acknowledged
    pub fn port_status(&self, n: u8) -> PortStatus {
        let v = self.r.read32(self.port(n));
        if v & CHANGES != 0 {
            self.r.write32(self.port(n), v & (KEEP | CHANGES));
        }
        PortStatus {
            connected: v & CONNECTED != 0,
            enabled: v & ENABLED != 0,
            resetting: v & PORT_RESET != 0,
            reconnected: v & RECONNECTED != 0,
            speed: (v >> 10 & 15) as u8,
        }
    }
    pub fn reset_port(&self, n: u8) {
        let v = self.r.read32(self.port(n));
        // A USB 3 link that is not up needs more than the usual reset.
        let warm = self.ports[n as usize - 1].fast && v & ENABLED == 0;
        self.r.write32(self.port(n), v & KEEP | if warm { WARM_RESET } else { PORT_RESET });
    }
}

/// Put a request into a ring. Returns its address.
pub fn push(ring: &mut Ring, memory: &Dma, trb: Trb) -> u64 {
    let at = ring.push(trb, memory.address(ring.at), |at, [a, b, c, control]| {
        memory.write(at, [a, b, c]);
        memory.write(at + 12, control); // now the controller may take it
    });
    memory.address(at)
}
