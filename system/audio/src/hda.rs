//! The controller: commands to the codecs, and one stream of samples that it
//! fetches from memory in a circle. Offsets and bits are those of the High
//! Definition Audio specification, chapter 3.
use alloc::vec::Vec;
use ::audio::codec::{Codec, Format, Link, STREAM};
use ::audio::Frame;
use user::driver::{Device, Dma, Registers};
use user::*;

const CAPABILITIES: usize = 0x00;
const CONTROL: usize = 0x08;
const CODECS: usize = 0x0E;
const INTERRUPTS: usize = 0x20;
const INTERRUPT_STATUS: usize = 0x24;
const COMMANDS: usize = 0x40;
const ANSWERS: usize = 0x50;
// In the registers of these two rings
const ADDRESS: usize = 0x00;
const WRITTEN: usize = 0x08;
/// For commands, how far the controller has read; for answers, how many until it
/// interrupts
const READ: usize = 0x0A;
const RING_CONTROL: usize = 0x0C;
const RING_STATUS: usize = 0x0D;
const RING_SIZE: usize = 0x0E;
const RESET_POINTER: u16 = 1 << 15;
// Bits of CONTROL
const RUNNING: u32 = 1;
const ACCEPT_REPORTS: u32 = 1 << 8;
// Bits of INTERRUPTS
const ALL: u32 = 1 << 31;
const OF_ANSWERS: u32 = 1 << 30;
// Registers of a stream
const STREAMS: usize = 0x80;
const STREAM_SIZE: usize = 0x20;
const STREAM_CONTROL: usize = 0x00;
const STREAM_STATUS: usize = 0x03;
const POSITION: usize = 0x04;
const LENGTH: usize = 0x08;
const LAST: usize = 0x0C;
const FORMAT: usize = 0x12;
const LIST: usize = 0x18;
// Bits of STREAM_CONTROL
const STREAM_RESET: u32 = 1;
const RUN: u32 = 1 << 1;
const INTERRUPT: u32 = 1 << 2;
/// Written as 1 to acknowledge them
const STREAM_EVENTS: u8 = 0x1C;

const PAGE: usize = 4096;
// What is where in the DMA memory
const COMMAND_RING: usize = 0;
const ANSWER_RING: usize = 2048;
const PAGE_LIST: usize = PAGE;
const SOUND: usize = 2 * PAGE;
const SOUND_PAGES: usize = 8;

/// How far ahead the sound is mixed: 64 ms at 48 kHz. That is how long a new sound
/// takes while others play, and how late this process may be.
const AHEAD: u64 = 3072;
const PART: usize = 256;
/// What the hardware may still be reading although it says that it is further
const GUARD: u64 = 256;

fn wait_until(ms: u64, condition: impl Fn() -> bool) -> bool {
    let end = uptime_ms() + ms;
    // An answer takes a fraction of a millisecond, a sleep several.
    for tries in 0u64.. {
        if condition() {
            return true;
        }
        if tries > 2000 {
            sleep_ms(1);
        }
        if uptime_ms() > end {
            break;
        }
    }
    false
}

/// Commands and answers
struct Rings {
    r: Registers,
    dma: Dma,
    command: u16,
    commands: u16,
    answer: u16,
    answers: u16,
    /// A codec has reported something that nobody asked for.
    reported: bool,
}

struct CodecLink<'a> {
    rings: &'a mut Rings,
    codec: u32,
    /// It does not answer. Do not wait again and again.
    lost: bool,
}
impl Link for CodecLink<'_> {
    fn ask(&mut self, node: u32, command: u32) -> u32 {
        if self.lost {
            return 0;
        }
        let answer = self.rings.ask(self.codec, node << 20 | command);
        self.lost = answer.is_none();
        answer.unwrap_or(0)
    }
    fn rest(&mut self) {
        sleep_ms(5);
    }
}

impl Rings {
    fn new(r: Registers, dma: Dma) -> Self {
        // The largest size that the controller offers
        let size = |ring: usize| {
            let offered = r.read8(ring + RING_SIZE);
            let (code, entries) = [(2, 256), (1, 16), (0, 2)].into_iter().find(|s| offered >> (4 + s.0) & 1 != 0).unwrap_or((2, 256));
            r.write8(ring + RING_SIZE, code);
            entries
        };
        let (commands, answers) = (size(COMMANDS), size(ANSWERS));
        for (ring, at) in [(COMMANDS, COMMAND_RING), (ANSWERS, ANSWER_RING)] {
            r.write32(ring + ADDRESS, dma.address(at) as u32);
            r.write32(ring + ADDRESS + 4, (dma.address(at) >> 32) as u32);
        }
        // Not every controller shows this bit, and after the reset of everything
        // the pointers should be 0 already.
        r.write16(COMMANDS + READ, RESET_POINTER);
        wait_until(5, || r.read16(COMMANDS + READ) & RESET_POINTER != 0);
        r.write16(COMMANDS + READ, 0);
        wait_until(5, || r.read16(COMMANDS + READ) & RESET_POINTER == 0);
        r.write16(COMMANDS + WRITTEN, 0);
        r.write16(ANSWERS + WRITTEN, RESET_POINTER);
        r.write16(ANSWERS + READ, 1);
        // Start both, and have the answers interrupt: reports are among them.
        r.write8(COMMANDS + RING_CONTROL, 2);
        r.write8(ANSWERS + RING_CONTROL, 2 | 1);
        Self { r, dma, command: 0, commands, answer: 0, answers, reported: false }
    }
    /// The next answer, as (answer, who and why)
    fn take(&mut self) -> Option<(u32, u32)> {
        // QEMU sends no more before this is acknowledged.
        self.r.write8(ANSWERS + RING_STATUS, 5);
        if self.r.read16(ANSWERS + WRITTEN) % self.answers == self.answer {
            return None;
        }
        self.answer = (self.answer + 1) % self.answers;
        let at = ANSWER_RING + self.answer as usize * 8;
        let (answer, from) = (self.dma.read(at), self.dma.read::<u32>(at + 4));
        if from >> 4 & 1 != 0 {
            self.reported = true;
            return self.take();
        }
        Some((answer, from & 15))
    }
    /// None if the codec does not answer.
    fn ask(&mut self, codec: u32, command: u32) -> Option<u32> {
        while self.take().is_some() {} // too late for an earlier question
        self.command = (self.command + 1) % self.commands;
        self.dma.write(COMMAND_RING + self.command as usize * 4, codec << 28 | command);
        self.r.write16(COMMANDS + WRITTEN, self.command);
        let r = self.r;
        for _ in 0..8 {
            let seen = self.answer;
            if !wait_until(50, || r.read16(ANSWERS + WRITTEN) % self.answers != seen) {
                return None;
            }
            match self.take() {
                Some((answer, from)) if from == codec => return Some(answer),
                _ => {}
            }
        }
        None
    }
}

/// The card, once an output has been found
pub struct Card {
    rings: Rings,
    codec: Codec,
    address: u32,
    /// Registers of the stream
    stream: usize,
    interrupts: u32,
    pub running: bool,
    /// Frames played and mixed since the start of this process. What is in the
    /// buffer ends at `clean`: after `mixed`, there is silence.
    pub played: u64,
    pub mixed: u64,
    clean: u64,
    /// When `played` was true
    seen_ms: u64,
    /// (how often we were late, for how many frames)
    pub late: (u64, u64),
}

impl Card {
    /// Bring the controller from any state to a fresh start. None if nothing is
    /// connected that could be heard.
    pub fn new(device: &Device) -> Option<Self> {
        let r = device.registers(0).unwrap();
        let capabilities = r.read16(CAPABILITIES) as usize;
        assert!(capabilities != 0xFFFF, "the controller does not respond");
        let (outputs, inputs, both) = (capabilities >> 12 & 15, capabilities >> 8 & 15, capabilities >> 3 & 31);

        // Whatever the firmware or an earlier instance has left: first stop the
        // transfers, then reset everything, the codecs included.
        if r.read32(CONTROL) & RUNNING != 0 {
            let streams = (0..outputs + inputs + both).map(|n| STREAMS + n * STREAM_SIZE);
            streams.clone().for_each(|s| r.write32(s + STREAM_CONTROL, 0));
            [COMMANDS, ANSWERS].iter().for_each(|ring| r.write8(ring + RING_CONTROL, 0));
            wait_until(50, || streams.clone().all(|s| r.read32(s + STREAM_CONTROL) & RUN == 0));
        }
        r.write32(CONTROL, 0);
        assert!(wait_until(100, || r.read32(CONTROL) & RUNNING == 0), "the controller does not stop");
        sleep_ms(1);
        r.write32(CONTROL, RUNNING);
        assert!(wait_until(100, || r.read32(CONTROL) & RUNNING != 0), "the controller does not start");
        sleep_ms(1); // the codecs have to say that they are there

        let present = r.read16(CODECS);
        if present == 0 || outputs == 0 {
            return None;
        }
        r.write16(CODECS, present);
        r.write32(INTERRUPTS, 0);
        r.write32(CONTROL, RUNNING | ACCEPT_REPORTS);
        let mut rings = Rings::new(r, Dma::new(2 + SOUND_PAGES).unwrap());
        let (address, codec) = (0..15).filter(|n| present >> n & 1 != 0).find_map(|n| {
            Some((n, Codec::new(&mut CodecLink { rings: &mut rings, codec: n, lost: false })?))
        })?;
        let mut card = Self {
            rings,
            codec,
            address,
            stream: STREAMS + inputs * STREAM_SIZE,
            interrupts: 1 << inputs,
            running: false,
            played: 0,
            mixed: 0,
            clean: 0,
            seen_ms: 0,
            late: (0, 0),
        };
        card.route();
        r.write32(INTERRUPTS, ALL | OF_ANSWERS | card.interrupts);
        Some(card)
    }

    fn route(&mut self) {
        self.rings.reported = false;
        self.codec.route(&mut CodecLink { rings: &mut self.rings, codec: self.address, lost: false });
    }
    pub fn format(&self) -> Format {
        self.codec.format
    }
    fn frame_size(&self) -> usize {
        if self.format().wide { 8 } else { 4 }
    }
    /// Frames in the circle
    fn circle(&self) -> u64 {
        (SOUND_PAGES * PAGE / self.frame_size()) as u64
    }

    /// Acknowledge everything, or there will be no other interrupt.
    pub fn interrupt(&mut self) {
        let r = self.rings.r;
        for _ in 0..8 {
            let status = r.read32(INTERRUPT_STATUS);
            if status & (OF_ANSWERS | self.interrupts) == 0 {
                break;
            }
            r.write8(self.stream + STREAM_STATUS, STREAM_EVENTS);
            while self.rings.take().is_some() {}
        }
        if self.rings.reported {
            self.route();
        }
    }

    /// Start to play from the beginning of the buffer, with `mix(time, out)`.
    pub fn start(&mut self, mix: impl FnMut(u64, &mut [Frame])) {
        let (r, s) = (self.rings.r, self.stream);
        r.write32(s + STREAM_CONTROL, STREAM_RESET);
        let reset = wait_until(50, || r.read32(s + STREAM_CONTROL) & STREAM_RESET != 0);
        r.write32(s + STREAM_CONTROL, 0);
        assert!(reset && wait_until(50, || r.read32(s + STREAM_CONTROL) & STREAM_RESET == 0), "the stream cannot be reset");

        for page in 0..SOUND_PAGES {
            let entry = PAGE_LIST + page * 16;
            self.rings.dma.write(entry, self.rings.dma.address(SOUND + page * PAGE));
            self.rings.dma.write(entry + 8, PAGE as u32);
            self.rings.dma.write(entry + 12, 1u32); // interrupt
        }
        r.write32(s + LIST, self.rings.dma.address(PAGE_LIST) as u32);
        r.write32(s + LIST + 4, (self.rings.dma.address(PAGE_LIST) >> 32) as u32);
        r.write32(s + LENGTH, (SOUND_PAGES * PAGE) as u32);
        r.write16(s + LAST, SOUND_PAGES as u16 - 1);
        r.write16(s + FORMAT, self.format().code as u16);

        // Time goes on in whole circles, so that it tells the place in the buffer.
        self.played = self.mixed.next_multiple_of(self.circle());
        (self.mixed, self.clean) = (self.played, self.played);
        self.seen_ms = uptime_ms();
        self.running = true;
        self.fill(mix);
        r.write8(s + STREAM_STATUS, STREAM_EVENTS);
        r.write32(s + STREAM_CONTROL, STREAM << 20 | RUN | INTERRUPT);
    }
    pub fn stop(&mut self) {
        let (r, s) = (self.rings.r, self.stream);
        r.write32(s + STREAM_CONTROL, 0);
        wait_until(50, || r.read32(s + STREAM_CONTROL) & RUN == 0);
        r.write8(s + STREAM_STATUS, STREAM_EVENTS);
        self.running = false;
        self.played = self.mixed;
    }

    /// See how far the card is, and mix what it needs next.
    pub fn advance(&mut self, mix: impl FnMut(u64, &mut [Frame])) {
        let (circle, now) = (self.circle(), uptime_ms());
        let at = self.rings.r.read32(self.stream + POSITION) as u64 / self.frame_size() as u64;
        assert!(at <= circle, "the card plays at an impossible position");
        let mut by = (at + circle - self.played % circle) % circle;
        // The position does not tell whether the card went around meanwhile, nor
        // whether a small step back was really one.
        let expected = (now - self.seen_ms) * self.format().rate / 1000;
        if by > expected + circle / 2 {
            return;
        }
        by += (expected + circle / 2 - by) / circle * circle;
        self.played += by;
        self.seen_ms = now;
        if self.played > self.mixed {
            let mixed = self.played + GUARD;
            self.late = (self.late.0 + 1, self.late.1 + mixed - self.mixed);
            self.mixed = mixed;
            self.clean = self.clean.max(self.played);
            self.silence(self.mixed);
        }
        self.fill(mix);
    }
    fn fill(&mut self, mut mix: impl FnMut(u64, &mut [Frame])) {
        let mut part = [[0; 2]; PART];
        while self.mixed + PART as u64 <= self.played + AHEAD.min(self.circle() - 2 * GUARD) {
            mix(self.mixed, &mut part);
            self.store(self.mixed, &part);
            self.mixed += PART as u64;
        }
        self.clean = self.clean.max(self.mixed);
        self.silence(self.played + self.circle() - GUARD);
    }
    /// Replace old sound by silence up to this time, in case we are late.
    fn silence(&mut self, end: u64) {
        while self.clean < end {
            let count = (end - self.clean).min(PART as u64);
            self.store(self.clean, &[[0; 2]; PART][..count as usize]);
            self.clean += count;
        }
    }
    fn store(&self, time: u64, frames: &[Frame]) {
        let (circle, size) = (self.circle() as usize, self.frame_size());
        let mut bytes = Vec::with_capacity(frames.len() * size);
        for s in frames.iter().flatten() {
            if size == 8 {
                bytes.extend([0; 2]); // the sample is in the upper half
            }
            bytes.extend(s.to_le_bytes());
        }
        let at = (time % circle as u64) as usize * size;
        let (now, later) = bytes.split_at(bytes.len().min(circle * size - at));
        self.rings.dma.store(SOUND + at, now);
        self.rings.dma.store(SOUND, later);
    }
}
