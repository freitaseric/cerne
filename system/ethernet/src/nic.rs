//! The card: Intel's 82574 and its relatives (e1000e), and the older 8254x
//! (e1000), which have the same registers. Chapter numbers are those of the 82574
//! datasheet.
use alloc::boxed::Box;
use user::driver::{Device, Dma, Registers};
use user::net::{Counters, HEADER, MAX_FRAME};
use user::*;

// Registers
const CTRL: usize = 0x00;
const DEVICE_STATUS: usize = 0x08;
const CTRL_EXT: usize = 0x18;
const MDIC: usize = 0x20;
const ICR: usize = 0xC0;
const IMS: usize = 0xD0;
const IMC: usize = 0xD8;
const RCTL: usize = 0x100;
const TCTL: usize = 0x400;
const TIPG: usize = 0x410;
const EXTCNF_CTRL: usize = 0xF00;
/// Base address (low, high), length, and, 8 bytes further each, head and tail
const RX_QUEUE: usize = 0x2800;
const TX_QUEUE: usize = 0x3800;
const TXDCTL: usize = 0x3828;
const TARC: usize = 0x3840;
const MISSED: usize = 0x4010;
const GROUPS: usize = 0x5200;
const ADDRESS: usize = 0x5400;
const GCR: usize = 0x5B00;
const GCR2: usize = 0x5B64;

// CTRL
const NO_BUS_MASTER: u32 = 1 << 2;
const LINK_UP: u32 = 1 << 6;
const RESET: u32 = 1 << 26;
/// Link reset, inverted loss of signal, forced speed and duplex, both kinds of
/// flow control
const CTRL_OFF: u32 = NO_BUS_MASTER | 1 << 3 | 1 << 7 | 1 << 11 | 1 << 12 | 1 << 27 | 1 << 28;
// DEVICE_STATUS
const HAS_LINK: u32 = 1 << 1;
const BUS_MASTER: u32 = 1 << 19;
// Interrupts
const SENT: u32 = 1;
const LINK_CHANGED: u32 = 1 << 2;
const RECEIVED: u32 = 1 << 7;
/// RCTL and TCTL: on
const ENABLE: u32 = 1 << 1;
/// RCTL: accept broadcasts, take away the checksum. Buffers of 2 KiB are the
/// default, and so is dropping longer frames.
const RECEIVE: u32 = ENABLE | 1 << 15 | 1 << 26;
/// TCTL: fill up short frames; the usual limits for collisions
const TRANSMIT: u32 = ENABLE | 1 << 3 | 0x0F << 4 | 0x3F << 12;
// Registers of the PHY, the part that deals with the cable
const PHY_CONTROL: u32 = 0;
const PHY_NEGOTIATE: u16 = 1 << 12;
const PHY_OFF: u16 = 1 << 11 | 1 << 10;
const PHY_RESTART: u16 = 1 << 9;

/// Descriptors in each queue; they fill a page. The card may have all but one.
const QUEUE: usize = 256;
const BUFFER: usize = 2048;
const RX_RING: usize = 0;
const TX_RING: usize = QUEUE * 16;
const RX_BUFFERS: usize = 2 * TX_RING;
const TX_BUFFERS: usize = RX_BUFFERS + QUEUE * BUFFER;
const PAGES: usize = (TX_BUFFERS + QUEUE * BUFFER) / 4096;
const _: () = assert!(QUEUE * 16 == 4096 && MAX_FRAME <= BUFFER);

/// Second half of a descriptor, whose first is the buffer's address. Bits 0 to 15
/// are the frame's length.
const DONE: u64 = 1 << 32;
const WHOLE_FRAME: u64 = 1 << 33;
/// Checksum, symbol, sequence, carrier and data error
const DAMAGED: u64 = 0x97 << 40;
/// To send: the whole frame, append the checksum, report when done
const SEND: u64 = (1 | 1 << 1 | 1 << 3) << 24;
/// Shorter frames are filled up with zeros. The card would do that too, but with
/// less than 17 bytes it can hang.
const SHORTEST: usize = 60;

/// How long a frame may wait for the card
const PATIENCE_MS: u64 = 2000;

/// Length of a received frame, unless it cannot be one.
const fn length(descriptor: u64) -> Option<usize> {
    let len = descriptor as u16 as usize;
    let good = descriptor & WHOLE_FRAME != 0 && descriptor & DAMAGED == 0 && len >= HEADER && len <= MAX_FRAME;
    if good { Some(len) } else { None }
}
const _: () = {
    let good = DONE | WHOLE_FRAME;
    assert!(matches!(length(good | 60), Some(60)) && matches!(length(good | 1514), Some(1514)));
    assert!(length(good | 13).is_none() && length(good | 1515).is_none() && length(good | 0xFFFF).is_none());
    assert!(length(DONE | 60).is_none() && length(good | 60 | 1 << 40).is_none() && length(good | 60 | 1 << 47).is_none());
    assert!(length(good | 60 | 0xFFFF << 16 | 0xFFFF << 48).is_some()); // IP checksum and VLAN
};

pub struct Nic {
    r: Registers,
    pcie: bool,
    memory: Dma,
    pub mac: [u8; 6],
    /// Mbit/s, 0 without a link
    pub speed: u64,
    counters: Counters,
    /// Frames since the last reset; modulo QUEUE, the next descriptor
    taken: u64,
    queued: u64,
    done: u64,
    /// `done` at the last look, and since when it has not moved with work to do
    seen: u64,
    stuck_since: Option<u64>,
    /// Somebody waits for room to send
    refused: bool,
    frame: Box<[u8; MAX_FRAME]>,
}

impl Nic {
    pub fn new(device: &Device) -> Self {
        let r = device.registers(0).unwrap();
        let pcie = !matches!(device.model().1, 0x100E | 0x100F);
        stop(&r, pcie);
        let mut nic = Self {
            r,
            pcie,
            memory: Dma::new(PAGES).unwrap(),
            mac: [0; 6],
            speed: 0,
            counters: Counters::default(),
            taken: 0,
            queued: 0,
            done: 0,
            seen: 0,
            stuck_since: None,
            refused: false,
            frame: Box::new([0; MAX_FRAME]),
        };
        nic.start();
        nic
    }

    fn set(&self, register: usize, clear: u32, set: u32) {
        self.r.write32(register, self.r.read32(register) & !clear | set);
    }

    /// Set up the card after `stop`, with empty queues.
    fn start(&mut self) {
        let r = self.r;
        // The reset has read it from the card's own memory.
        let (low, high) = (r.read32(ADDRESS), r.read32(ADDRESS + 4));
        let ([a, b, c, d], [e, f, ..]) = (low.to_le_bytes(), high.to_le_bytes());
        self.mac = [a, b, c, d, e, f];
        assert!(a & 1 == 0 && self.mac != [0; 6], "the card has no address: {:02x?}", self.mac);
        r.write32(ADDRESS + 4, high | 1 << 31); // valid
        (0..128).for_each(|i| r.write32(GROUPS + 4 * i, 0));

        if self.pcie {
            // Bits that the datasheet or its errata ask for, as in Linux. The last
            // two avoid lost answers from memory when the bus saves power.
            self.set(TXDCTL, 0x3F << 16, 1 << 24 | 1 << 22 | 1 << 16);
            self.set(TARC, 0xF << 27, 1 << 26);
            self.set(CTRL, 1 << 29, 0);
            self.set(GCR, 0, 1 << 27 | 1 << 22);
            self.set(GCR2, 0, 1);
            // The last bit tells the firmware that the card has a driver.
            self.set(CTRL_EXT, 1 << 23, 1 << 22 | 1 << 28);
        }
        // shortcut: no flow control, so a slower receiver loses frames instead of
        // pausing us; take over what the PHY has negotiated if that hurts
        self.set(CTRL, CTRL_OFF, LINK_UP);
        self.wake_phy();

        (self.taken, self.queued, self.done, self.seen, self.stuck_since) = (0, 0, 0, 0, None);
        for i in 0..QUEUE {
            self.memory.write(RX_RING + 16 * i, [self.memory.address(RX_BUFFERS + BUFFER * i), 0]);
            self.memory.write(TX_RING + 16 * i, [0u64; 2]);
        }
        for (queue, ring) in [(RX_QUEUE, RX_RING), (TX_QUEUE, TX_RING)] {
            let at = self.memory.address(ring);
            r.write32(queue, at as u32);
            r.write32(queue + 4, (at >> 32) as u32);
            r.write32(queue + 8, QUEUE as u32 * 16);
            r.write32(queue + 0x10, 0);
            r.write32(queue + 0x18, 0);
        }
        r.write32(TIPG, 8 | 8 << 10 | 6 << 20); // gaps between frames, for copper
        r.write32(TCTL, TRANSMIT);
        r.write32(RCTL, RECEIVE);
        r.write32(RX_QUEUE + 0x18, QUEUE as u32 - 1);
        r.write32(IMS, LINK_CHANGED | RECEIVED);
        self.speed = self.link();
    }

    /// The PHY negotiates by itself, unless an earlier system has turned that off.
    fn wake_phy(&self) {
        if !own_phy(&self.r, self.pcie) {
            println!("ethernet: the firmware keeps the PHY");
            return;
        }
        let access = |command: u32| {
            self.r.write32(MDIC, command | PHY_CONTROL << 16 | 1 << 21);
            let ready = wait_until(10, || self.r.read32(MDIC) & (1 << 28 | 1 << 30) != 0);
            let v = self.r.read32(MDIC);
            (ready && v & 1 << 30 == 0).then_some(v as u16)
        };
        match access(2 << 26) {
            Some(v) if v & PHY_OFF != 0 || v & PHY_NEGOTIATE == 0 => {
                access(1 << 26 | (v & !PHY_OFF | PHY_NEGOTIATE | PHY_RESTART) as u32);
            }
            Some(_) => {}
            None => println!("ethernet: the PHY does not answer"),
        }
        free_phy(&self.r, self.pcie);
    }

    fn link(&self) -> u64 {
        let status = self.r.read32(DEVICE_STATUS);
        // What is read from a device that is not there
        assert!(status != !0, "the card is gone");
        if status & HAS_LINK == 0 { 0 } else { [10, 100, 1000, 1000][status as usize >> 6 & 3] }
    }

    /// See what has happened. Returns whether there is news for the client.
    pub fn look(&mut self) -> bool {
        self.r.read32(ICR); // also acknowledges
        let speed = self.link();
        let mut news = speed != self.speed;
        if news {
            self.speed = speed;
            println!("ethernet: link {speed} Mbit/s");
        }
        self.collect();
        if self.queued == self.done || self.done != self.seen {
            (self.seen, self.stuck_since) = (self.done, None);
        } else {
            let now = uptime_ms();
            if now - *self.stuck_since.get_or_insert(now) > PATIENCE_MS {
                // Without a link, this is normal: the card keeps what it has.
                println!("ethernet: reset, {} frames were not sent", self.queued - self.done);
                self.counters.unsent += self.queued - self.done;
                self.count_missed();
                stop(&self.r, self.pcie);
                self.start();
                news = true;
            }
        }
        if self.refused && self.has_room() {
            self.refused = false;
            self.r.write32(IMC, SENT);
            news = true;
        }
        news || self.has_frame()
    }

    /// Count what the card has sent.
    fn collect(&mut self) {
        while self.done < self.queued {
            let at = TX_RING + 16 * (self.done as usize % QUEUE);
            if self.memory.read::<u64>(at + 8) & DONE == 0 {
                break;
            }
            self.done += 1;
            self.counters.sent += 1;
        }
    }
    fn has_room(&self) -> bool {
        self.queued - self.done < QUEUE as u64 - 1
    }

    pub fn send(&mut self, frame: &[u8]) -> Result<()> {
        if !(HEADER..=MAX_FRAME).contains(&frame.len()) {
            return Err(Errno::Invalid);
        }
        if self.speed == 0 {
            self.counters.unsent += 1;
            return Ok(());
        }
        self.collect();
        if !self.has_room() {
            self.refused = true;
            self.r.write32(IMS, SENT);
            return Err(Errno::Full);
        }
        let i = self.queued as usize % QUEUE;
        let buffer = TX_BUFFERS + BUFFER * i;
        self.memory.store(buffer, frame);
        if frame.len() < SHORTEST {
            self.memory.store(buffer + frame.len(), &[0; SHORTEST][frame.len()..]);
        }
        let len = frame.len().max(SHORTEST) as u64;
        self.memory.write(TX_RING + 16 * i, [self.memory.address(buffer), SEND | len]);
        self.queued += 1;
        self.r.write32(TX_QUEUE + 0x18, (self.queued % QUEUE as u64) as u32);
        Ok(())
    }

    fn descriptor(&self) -> u64 {
        self.memory.read(RX_RING + 16 * (self.taken as usize % QUEUE) + 8)
    }
    fn has_frame(&self) -> bool {
        self.descriptor() & DONE != 0
    }
    /// The oldest frame that has arrived. It stays the oldest until `take`.
    pub fn oldest(&mut self) -> Option<&[u8]> {
        while self.has_frame() {
            if let Some(len) = length(self.descriptor()) {
                self.memory.load(RX_BUFFERS + BUFFER * (self.taken as usize % QUEUE), &mut self.frame[..len]);
                return Some(&self.frame[..len]);
            }
            self.counters.bad += 1;
            self.give_back();
        }
        None
    }
    pub fn take(&mut self) {
        self.counters.received += 1;
        self.give_back();
    }
    /// Throw away what has arrived.
    pub fn discard(&mut self) {
        // No more than once around: what arrives meanwhile interrupts again.
        for _ in 0..QUEUE {
            if !self.has_frame() {
                break;
            }
            self.counters.missed += 1;
            self.give_back();
        }
    }
    /// Let the card have the oldest buffer again.
    fn give_back(&mut self) {
        let i = self.taken as usize % QUEUE;
        self.memory.write(RX_RING + 16 * i, [self.memory.address(RX_BUFFERS + BUFFER * i), 0]);
        self.taken += 1;
        self.r.write32(RX_QUEUE + 0x18, i as u32);
    }

    /// The card counts what it had no buffer for, and starts again when read.
    fn count_missed(&mut self) {
        self.counters.missed += self.r.read32(MISSED) as u64;
    }
    pub fn counters(&mut self) -> Counters {
        self.collect();
        self.count_missed();
        self.counters
    }

    /// For tests: stop sending, as a broken card would.
    pub fn hang(&mut self) {
        self.set(TCTL, ENABLE, 0);
    }
}

/// Stop whatever the card is doing and reset it (chapter 4.6).
fn stop(r: &Registers, pcie: bool) {
    r.write32(IMC, !0);
    r.write32(RCTL, 0);
    r.write32(TCTL, 1 << 3);
    if pcie {
        r.write32(CTRL, r.read32(CTRL) | NO_BUS_MASTER);
        // If this takes too long, the reset is the only hope left.
        wait_until(100, || r.read32(DEVICE_STATUS) & BUS_MASTER == 0);
    }
    sleep_ms(10); // frames that are on their way
    let owner = own_phy(r, pcie);
    r.write32(CTRL, r.read32(CTRL) | RESET);
    // It must not be touched at first. Then it reads its settings, and sets up the PHY.
    sleep_ms(40);
    assert!(wait_until(100, || r.read32(CTRL) & RESET == 0), "the card does not come out of its reset");
    if owner {
        free_phy(r, pcie);
    }
    r.write32(IMC, !0);
    r.read32(ICR);
}

/// The 82574's own firmware uses the PHY too.
fn own_phy(r: &Registers, pcie: bool) -> bool {
    !pcie || wait_until(100, || {
        r.write32(EXTCNF_CTRL, r.read32(EXTCNF_CTRL) | 1 << 5);
        r.read32(EXTCNF_CTRL) & 1 << 5 != 0
    })
}
fn free_phy(r: &Registers, pcie: bool) {
    if pcie {
        r.write32(EXTCNF_CTRL, r.read32(EXTCNF_CTRL) & !(1 << 5));
    }
}

fn wait_until(ms: u64, mut condition: impl FnMut() -> bool) -> bool {
    let start = uptime_ms();
    while !condition() {
        if uptime_ms() - start > ms {
            return false;
        }
        sleep_ms(1);
    }
    true
}
