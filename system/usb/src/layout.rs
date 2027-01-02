//! What the controller reads from memory: rings of requests (TRBs), and the
//! contexts that describe devices. Chapters 4 and 6 of the xHCI specification.
use crate::{FULL, HIGH, LOW};

/// Transfer request block: three words of parameters and one of control, whose
/// bit 0 is the cycle bit.
pub type Trb = [u32; 4];

/// TRBs in a ring, the last of which leads back to the start
pub const RING: usize = 16;
pub const RING_BYTES: usize = RING * 16;

const LINK: u32 = 6 << 10;
const TOGGLE: u32 = 1 << 1;

/// Where the driver is in a ring. The controller owns the TRBs whose cycle bit
/// is the current one; that alternates from round to round.
pub struct Ring {
    /// Where the ring begins, in the driver's memory
    pub at: usize,
    next: usize,
    cycle: bool,
}

impl Ring {
    /// The memory there must be zeroed.
    pub fn new(at: usize) -> Self {
        Self { at, next: 0, cycle: true }
    }
    /// Add a request by way of `write(offset, trb)`, which must write the last word
    /// last. `start` is the ring's address for the device. Returns the offset.
    ///
    /// The caller must not have more than `RING - 2` requests under way.
    pub fn push(&mut self, trb: Trb, start: u64, mut write: impl FnMut(usize, Trb)) -> usize {
        let cycle = self.cycle as u32;
        let at = self.at + self.next * 16;
        write(at, [trb[0], trb[1], trb[2], trb[3] & !1 | cycle]);
        self.next += 1;
        if self.next == RING - 1 {
            write(self.at + self.next * 16, [start as u32, (start >> 32) as u32, 0, LINK | TOGGLE | cycle]);
            self.next = 0;
            self.cycle = !self.cycle;
        }
        at
    }
    /// Where the next request goes, in the form that the controller wants
    pub fn position(&self, start: u64) -> u64 {
        start + self.next as u64 * 16 | self.cycle as u64
    }
}

/// Where a device is
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub speed: u8,
    /// From 1
    pub root_port: u8,
    /// Hubs on the way
    pub depth: u8,
    /// The ports of these hubs, 4 bits each
    route: u32,
    /// The high-speed hub that translates for a slower device: slot and port
    translator: (u8, u8),
}

/// More hubs in a row are not allowed.
pub const MAX_DEPTH: u8 = 5;

impl Place {
    pub fn root(port: u8, speed: u8) -> Self {
        Self { speed, root_port: port, depth: 0, route: 0, translator: (0, 0) }
    }
    /// The place at `port` of the hub that is here and has this slot
    pub fn behind(&self, slot: u8, port: u8, speed: u8) -> Option<Self> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        let translator = match (speed, self.speed) {
            (FULL | LOW, HIGH) => (slot, port),
            (FULL | LOW, _) => self.translator,
            _ => (0, 0),
        };
        let route = self.route | (port.min(15) as u32) << (4 * self.depth);
        Some(Self { speed, root_port: self.root_port, depth: self.depth + 1, route, translator })
    }
    /// The slot context. `last` is the highest endpoint; `hub` has the number of
    /// ports and the time a hub's translator needs, as in its descriptor.
    pub fn context(&self, last: u8, hub: Option<(u8, u8)>) -> [u32; 3] {
        let (ports, think) = hub.unwrap_or((0, 0));
        let (slot, port) = self.translator;
        [
            self.route | (self.speed as u32) << 20 | (hub.is_some() as u32) << 26 | (last as u32) << 27,
            (self.root_port as u32) << 16 | (ports as u32) << 24,
            slot as u32 | (port as u32) << 8 | (think as u32) << 16,
        ]
    }
}

/// Types of endpoints in their contexts
pub const CONTROL: u32 = 4;
pub const INTERRUPT_IN: u32 = 7;

/// An endpoint context. `ring` is from `Ring::position`.
pub fn endpoint(kind: u32, packet: u16, interval: u8, ring: u64) -> [u32; 5] {
    let packet = packet as u32;
    // Average length of a transfer, and the most that is moved per interval
    let load = if kind == CONTROL { 8 } else { packet | packet << 16 };
    [(interval as u32) << 16, 3 << 1 | kind << 3 | packet << 16, ring as u32, (ring >> 32) as u32, load]
}

/// How often to ask an interrupt endpoint: every 2^n times 125 microseconds
pub fn interval(speed: u8, in_descriptor: u8) -> u8 {
    let n = in_descriptor.max(1);
    match speed {
        FULL | LOW => 3 + n.ilog2() as u8, // it was in milliseconds
        _ => n.min(16) - 1,
    }
}
