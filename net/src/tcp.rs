//! One TCP connection: RFC 9293, with the congestion control of RFC 5681 and
//! 6582 (NewReno), the timer of RFC 6298, window scaling (RFC 7323), and the
//! protection against forged segments of RFC 5961.
//!
//! Instead of the eleven states of the RFC, this keeps what they are made of:
//! whether we have finished (`finish`), whether the other side knows
//! (`fin_acked`), and whether it has finished too (`peer_fin`).
//!
//! Every segment is acknowledged without delay, except that one acknowledgement
//! may do for two. Small pieces are sent at once (no Nagle's algorithm), so
//! programs should write in large ones.
use crate::{wire::*, Packet, Result, Time};
use abi::Errno;
use alloc::{collections::{BTreeMap, VecDeque}, vec::Vec};
use core::net::SocketAddrV4;

/// Data that has arrived and that the program has not read yet
pub const RECEIVE_BUFFER: usize = 128 << 10;
/// Data from the program that the other side has not acknowledged yet
pub const SEND_BUFFER: usize = 128 << 10;
/// Our windows are announced in units of 1 << this.
const SHIFT: u8 = 2;
/// Most pieces that wait for an earlier one
const MAX_PIECES: usize = 256;
/// Used if the other side does not say what it accepts
const DEFAULT_MSS: usize = 536;
const SMALLEST_MSS: usize = 64;

const FIRST_TIMEOUT: Time = 1000;
const MIN_TIMEOUT: Time = 200;
const MAX_TIMEOUT: Time = 60_000;
/// Timeouts in a row before the other side counts as gone: after about three
/// minutes, or 30 s for one that has never answered
const TRIES: u32 = 11;
const OPENING_TRIES: u32 = 5;
/// Twice the time that a segment may live in the network
const TIME_WAIT: Time = 60_000;
/// How long the other side may take to finish after our program has closed
const LINGER: Time = 60_000;
/// Answers to suspicious segments, per second
const MAX_CHALLENGES: u32 = 10;

pub const FIN: u8 = 1;
pub const SYN: u8 = 2;
pub const RST: u8 = 4;
const PSH: u8 = 8;
pub const ACK: u8 = 16;

/// Does sequence number `a` come before `b`?
fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

pub struct Segment<'a> {
    pub from: SocketAddrV4,
    pub to: SocketAddrV4,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    window: u16,
    mss: Option<u16>,
    scale: Option<u8>,
    data: &'a [u8],
}

impl<'a> Segment<'a> {
    pub fn parse(ip: &Ip<'a>) -> Option<Self> {
        let p = ip.data;
        let head = (*p.get(12)? >> 4) as usize * 4;
        if head < 20 || checksum_between(ip.from, ip.to, TCP, p) != 0 {
            return None;
        }
        let (mut options, data) = (p.get(20..head)?, &p[head..]);
        let (mut mss, mut scale) = (None, None);
        while let Some((&kind, rest)) = options.split_first() {
            options = match kind {
                0 => break,
                1 => rest,
                _ => {
                    // The length includes these two bytes.
                    let Some(value) = rest.first().and_then(|&len| options.get(2..len as usize)) else { break };
                    match (kind, value) {
                        (2, &[a, b]) => mss = Some(u16::from_be_bytes([a, b])),
                        (3, &[s]) => scale = Some(s.min(14)),
                        _ => {}
                    }
                    &options[2 + value.len()..]
                }
            };
        }
        Some(Self {
            from: SocketAddrV4::new(ip.from, be16(p, 0)?),
            to: SocketAddrV4::new(ip.to, be16(p, 2)?),
            seq: be32(p, 4)?,
            ack: be32(p, 8)?,
            flags: p[13],
            window: be16(p, 14)?,
            mss,
            scale,
            data,
        })
    }
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
    /// How many sequence numbers it uses
    fn len(&self) -> u32 {
        self.data.len() as u32 + self.has(SYN) as u32 + self.has(FIN) as u32
    }
}

struct Header {
    from: SocketAddrV4,
    to: SocketAddrV4,
    seq: u32,
    ack: u32,
    flags: u8,
    window: u16,
}
/// A segment that lacks the headers of IPv4 and Ethernet, which get `HEAD` bytes
fn write(h: &Header, options: &[u8], data: [&[u8]; 2]) -> Packet {
    let mut p = Vec::with_capacity(HEAD + 20 + options.len() + data[0].len() + data[1].len());
    p.resize(HEAD, 0);
    p.extend(h.from.port().to_be_bytes());
    p.extend(h.to.port().to_be_bytes());
    p.extend(h.seq.to_be_bytes());
    p.extend(h.ack.to_be_bytes());
    p.extend([(5 + options.len() as u8 / 4) << 4, h.flags]);
    p.extend(h.window.to_be_bytes());
    p.extend([0; 4]);
    p.extend(options);
    data.iter().for_each(|d| p.extend(*d));
    let sum = checksum_between(*h.from.ip(), *h.to.ip(), TCP, &p[HEAD..]);
    put(&mut p, HEAD + 16, &sum.to_be_bytes());
    p
}
/// The answer to a segment that belongs to no connection
pub fn reset(s: &Segment) -> Option<Packet> {
    if s.has(RST) {
        return None;
    }
    let (seq, ack, flags) = if s.has(ACK) { (s.ack, 0, RST) } else { (0, s.seq.wrapping_add(s.len()), RST | ACK) };
    Some(write(&Header { from: s.to, to: s.from, seq, ack, flags, window: 0 }, &[], [&[], &[]]))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    SynSent,
    SynReceived,
    /// From here on, all sequence numbers are known.
    Open,
    /// Both sides have finished. The other one may not know yet that we do.
    TimeWait,
    Closed,
}
use Phase::*;

pub struct Connection {
    pub local: SocketAddrV4,
    pub remote: SocketAddrV4,
    phase: Phase,
    error: Option<Errno>,
    /// Something has changed that the program may be waiting for.
    pub changed: bool,
    /// The program has closed it. Only the protocol still needs it.
    pub orphan: bool,

    // What we send
    /// The first number that is not acknowledged. `outgoing` starts there.
    una: u32,
    /// The next one to send; goes back to `una` after a timeout
    nxt: u32,
    /// After the last one that was ever sent
    max: u32,
    outgoing: VecDeque<u8>,
    /// What the other side accepts after `una`
    window: u32,
    max_window: u32,
    /// The segment that last told us about `window`
    window_from: (u32, u32),
    scale: u8,
    mss: usize,
    /// Nothing follows after `outgoing`.
    finish: bool,
    fin_acked: bool,
    /// `send` found no room.
    wants_room: bool,

    // When, and how much at once
    congestion: usize,
    threshold: usize,
    duplicates: u32,
    /// Recovering from a loss until this has been acknowledged
    recover: u32,
    recovering: bool,
    /// Send the first segment again.
    resend: bool,
    /// Send a byte although the window is closed, to learn whether it still is.
    probe: bool,
    smooth: Option<(Time, Time)>, // round trip, and how much it varies
    timeout: Time,
    /// An acknowledgement of this number, sent then, will tell the round trip.
    timing: Option<(u32, Time)>,
    /// Timeouts since the last progress: the next one takes twice as long.
    backoff: u32,
    /// Timeouts since the other side has given a sign of life
    tries: u32,
    timer: Option<Time>,
    /// While an orphan waits for the other side to finish
    deadline: Option<Time>,

    // What we receive
    /// The next number that we expect
    rcv: u32,
    incoming: VecDeque<u8>,
    /// Pieces that arrived too early, by their distance from the first number
    pieces: BTreeMap<u64, Vec<u8>>,
    /// Distance of `rcv` from the first number
    received: u64,
    /// The other side may send up to here.
    edge: u32,
    shift: u8,
    fin_at: Option<u32>,
    peer_fin: bool,
    /// The other side had finished before us.
    passive: bool,
    /// Segments that have arrived since our last acknowledgement
    unacknowledged: u32,
    /// How many, in which second
    challenges: (u32, Time),
}

impl Connection {
    fn new(local: SocketAddrV4, remote: SocketAddrV4, first: u32, mss: usize, phase: Phase) -> Self {
        Self {
            local, remote, phase, mss,
            error: None, changed: false, orphan: false,
            una: first, nxt: first, max: first, outgoing: VecDeque::new(),
            window: 0, max_window: 0, window_from: (0, 0), scale: 0,
            finish: false, fin_acked: false, wants_room: false,
            congestion: 10 * mss, threshold: usize::MAX, duplicates: 0, recover: first, recovering: false,
            resend: false, probe: false,
            smooth: None, timeout: FIRST_TIMEOUT, timing: None, backoff: 0, tries: 0, timer: None, deadline: None,
            rcv: 0, incoming: VecDeque::new(), pieces: BTreeMap::new(), received: 0, edge: 0, shift: SHIFT,
            fin_at: None, peer_fin: false, passive: false, unacknowledged: 0, challenges: (0, 0),
        }
    }
    /// The side that asks for the connection. `first` must be unpredictable, and
    /// `mss` is the most data that fits into a packet.
    pub fn connect(local: SocketAddrV4, remote: SocketAddrV4, first: u32, mss: usize) -> Self {
        Self::new(local, remote, first, mss, SynSent)
    }
    /// The side that was asked with `syn`.
    pub fn answer(syn: &Segment, first: u32, mss: usize) -> Self {
        let mut c = Self::new(syn.to, syn.from, first, mss, SynReceived);
        c.take_syn(syn);
        c
    }
    fn take_syn(&mut self, s: &Segment) {
        self.rcv = s.seq.wrapping_add(1);
        self.edge = self.rcv.wrapping_add(RECEIVE_BUFFER as u32);
        match s.scale {
            Some(scale) => self.scale = scale,
            None => self.shift = 0,
        }
        self.mss = self.mss.min(s.mss.map_or(DEFAULT_MSS, usize::from)).max(SMALLEST_MSS);
        self.congestion = 10 * self.mss;
        (self.window, self.max_window) = (s.window as u32, s.window as u32);
        self.window_from = (s.seq, s.ack);
    }

    /// Is the handshake over?
    pub fn is_open(&self) -> bool {
        !matches!(self.phase, SynSent | SynReceived)
    }
    pub fn is_closed(&self) -> bool {
        self.phase == Closed
    }
    pub fn is_waiting(&self) -> bool {
        self.phase == TimeWait
    }

    // --- For the program

    /// Takes as much as there is room for. `Busy` if there is none, or if the
    /// connection is not open yet.
    pub fn send(&mut self, data: &[u8]) -> Result<usize> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if !self.is_open() {
            return Err(Errno::Busy);
        }
        if data.is_empty() {
            return Ok(0);
        }
        if self.finish || self.phase != Open {
            return Err(Errno::PeerGone);
        }
        let n = data.len().min(SEND_BUFFER - self.outgoing.len());
        self.wants_room = n < data.len();
        self.outgoing.extend(&data[..n]);
        if n == 0 { Err(Errno::Busy) } else { Ok(n) }
    }
    /// 0 at the end, `Busy` if nothing has arrived. What came before an error is
    /// delivered first.
    pub fn receive(&mut self, out: &mut [u8]) -> Result<usize> {
        if self.incoming.is_empty() {
            return match self.error {
                Some(e) => Err(e),
                None if self.peer_fin || self.phase == Closed || out.is_empty() => Ok(0),
                None => Err(Errno::Busy),
            };
        }
        let n = out.len().min(self.incoming.len());
        let (a, b) = self.incoming.as_slices();
        let k = n.min(a.len());
        out[..k].copy_from_slice(&a[..k]);
        out[k..n].copy_from_slice(&b[..n - k]);
        self.incoming.drain(..n);
        // Tell the other side once it is worth it.
        if self.phase == Open && !self.peer_fin && self.new_room() >= RECEIVE_BUFFER / 4 {
            self.unacknowledged += 1;
        }
        Ok(n)
    }
    pub fn finish(&mut self) -> Result<()> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if !self.is_open() {
            return Err(Errno::Busy);
        }
        self.finish = true;
        Ok(())
    }
    /// The program does not want it any more. What it has sent still arrives.
    /// Returns a reset if the other side has to know that data was lost.
    pub fn close(&mut self, now: Time) -> Option<Packet> {
        self.orphan = true;
        if self.incoming.is_empty() && matches!(self.phase, Open | TimeWait) {
            self.finish = true;
            self.deadline = Some(now + LINGER);
            return None;
        }
        self.abort()
    }
    /// End it at once.
    pub fn abort(&mut self) -> Option<Packet> {
        let known = matches!(self.phase, SynReceived | Open);
        self.phase = Closed;
        known.then(|| self.segment(self.position(), RST | ACK, 0, 0))
    }
    pub fn fail(&mut self, error: Errno) {
        self.phase = Closed;
        self.error = Some(error);
        self.timer = None;
        self.changed = true;
        self.outgoing = VecDeque::new();
        self.pieces.clear();
    }

    // --- What arrives

    /// Returns the answer, if there has to be one at once.
    pub fn input(&mut self, now: Time, s: &Segment) -> Option<Packet> {
        match self.phase {
            SynSent => return self.input_first(now, s),
            Closed => return reset(s),
            _ => {}
        }
        let (len, window) = (s.len(), self.edge.wrapping_sub(self.rcv));
        let start = s.seq.wrapping_sub(self.rcv) as i32 as i64;
        // A closed window still lets in what comes next, without its data, for
        // what it acknowledges.
        if start >= window.max(1) as i64 || start + len.max(1) as i64 <= 0 {
            if s.has(RST) {
                return None;
            }
            if self.phase == SynReceived && s.flags & (SYN | ACK) == SYN && start == -1 {
                self.nxt = self.una; // it has not got our answer
                return None;
            }
            if self.phase == TimeWait && s.has(FIN) {
                self.timer = Some(now + TIME_WAIT);
            }
            return if len > 0 { Some(self.acknowledge()) } else { self.challenge(now) };
        }
        if s.has(RST) {
            // Only the exact number counts; anything else could be a guess.
            if start != 0 {
                return self.challenge(now);
            }
            let finished = self.phase == TimeWait || self.fin_acked && self.peer_fin;
            if finished { self.phase = Closed } else { self.fail(Errno::PeerGone) }
            return None;
        }
        if s.has(SYN) {
            return self.challenge(now);
        }
        if !s.has(ACK) {
            return None;
        }
        if self.phase == SynReceived {
            if s.ack != self.una.wrapping_add(1) || self.max == self.una {
                return reset(s);
            }
            self.open(now, s);
        } else if before(self.max, s.ack) || before(s.ack, self.una.wrapping_sub(self.max_window)) {
            return self.challenge(now);
        } else {
            self.take_ack(now, s);
        }

        if self.orphan && !s.data.is_empty() && !self.peer_fin {
            return self.abort(); // nobody will read this
        }
        let ack = self.take_data(s, start, window);
        if self.finish && self.fin_acked && self.peer_fin && self.phase == Open {
            if self.passive {
                self.phase = Closed;
            } else {
                (self.phase, self.timer) = (TimeWait, Some(now + TIME_WAIT));
            }
        }
        ack.then(|| self.acknowledge())
    }

    /// The answer to our SYN
    fn input_first(&mut self, now: Time, s: &Segment) -> Option<Packet> {
        if s.has(ACK) && (s.ack != self.una.wrapping_add(1) || self.max == self.una) {
            return reset(s);
        }
        if s.has(RST) {
            if s.has(ACK) {
                self.fail(Errno::Refused);
            }
            return None;
        }
        if !s.has(SYN) {
            return None;
        }
        // Data that comes along is not acknowledged, so it will come again.
        self.take_syn(s);
        if s.has(ACK) {
            self.open(now, s);
            return Some(self.acknowledge());
        }
        // Both sides have asked at the same time.
        (self.phase, self.nxt) = (SynReceived, self.una);
        None
    }
    fn open(&mut self, now: Time, s: &Segment) {
        self.phase = Open;
        self.una = s.ack;
        self.nxt = s.ack;
        self.max = s.ack;
        self.measure(now);
        (self.backoff, self.tries, self.timer) = (0, 0, None);
        self.window = if s.has(SYN) { s.window as u32 } else { (s.window as u32) << self.scale };
        self.max_window = self.max_window.max(self.window);
        self.window_from = (s.seq, s.ack);
        self.changed = true;
    }

    fn take_ack(&mut self, now: Time, s: &Segment) {
        let window = (s.window as u32) << self.scale;
        if before(self.una, s.ack) {
            let count = s.ack.wrapping_sub(self.una) as usize;
            self.una = s.ack;
            if before(self.nxt, self.una) {
                self.nxt = self.una;
            }
            self.fin_acked |= count > self.outgoing.len();
            self.outgoing.drain(..count.min(self.outgoing.len()));
            self.measure(now);
            (self.backoff, self.tries, self.duplicates) = (0, 0, 0);
            if self.recovering {
                if before(self.una, self.recover) {
                    // The next segment was lost, too.
                    self.resend = true;
                    self.congestion = self.congestion.saturating_sub(count).max(self.mss) + self.mss;
                } else {
                    self.recovering = false;
                    self.congestion = self.threshold;
                }
            } else if self.congestion < self.threshold {
                self.congestion += count.min(2 * self.mss);
            } else {
                self.congestion += (self.mss * self.mss / self.congestion).max(1);
            }
            self.congestion = self.congestion.min(2 * SEND_BUFFER);
            self.timer = (self.una != self.max).then(|| now + self.patience());
            if self.wants_room && self.outgoing.len() <= SEND_BUFFER * 3 / 4 {
                (self.wants_room, self.changed) = (false, true);
            }
            self.changed |= self.fin_acked;
        } else if s.ack == self.una && s.len() == 0 && window == self.window && window > 0 && self.una != self.max {
            self.duplicates += 1;
            if self.recovering {
                self.congestion = (self.congestion + self.mss).min(2 * SEND_BUFFER);
            } else if self.duplicates == 3 && before(self.recover, self.una) {
                self.slow_down();
                self.congestion = self.threshold + 3 * self.mss;
                (self.recovering, self.resend, self.recover) = (true, true, self.max);
            }
        }
        let (seq, ack) = self.window_from;
        if before(seq, s.seq) || seq == s.seq && !before(s.ack, ack) {
            if self.window == 0 && window > 0 {
                // What was sent while it was closed did not get in.
                (self.nxt, self.timer, self.backoff) = (self.una, None, 0);
            }
            (self.window, self.window_from) = (window, (s.seq, s.ack));
            self.max_window = self.max_window.max(window);
            if window == 0 && !self.orphan {
                self.tries = 0; // this may last
            }
        }
    }
    fn slow_down(&mut self) {
        let flight = self.max.wrapping_sub(self.una) as usize;
        self.threshold = (flight / 2).max(2 * self.mss);
    }
    /// An acknowledgement may tell how long the round trip takes.
    fn measure(&mut self, now: Time) {
        let Some((_, sent)) = self.timing.filter(|t| !before(self.una, t.0)) else { return };
        self.timing = None;
        let r = now - sent;
        let (trip, varies) = match self.smooth {
            None => (r, r / 2),
            Some((trip, varies)) => ((7 * trip + r) / 8, (3 * varies + trip.abs_diff(r)) / 4),
        };
        self.smooth = Some((trip, varies));
        self.timeout = (trip + (4 * varies).max(10)).clamp(MIN_TIMEOUT, MAX_TIMEOUT);
    }
    /// How long to wait for an acknowledgement: twice as long each time
    fn patience(&self) -> Time {
        (self.timeout << self.backoff.min(10)).min(MAX_TIMEOUT)
    }

    /// Returns whether to acknowledge at once.
    fn take_data(&mut self, s: &Segment, start: i64, window: u32) -> bool {
        if self.peer_fin || s.len() == 0 {
            return false;
        }
        let skip = (-start).clamp(0, s.data.len() as i64) as usize;
        let at = start.max(0) as usize; // less than the window, or 0
        let data = &s.data[skip..];
        let data = &data[..data.len().min(window as usize - at.min(window as usize))];
        let in_order = at == 0;
        let fin = start + s.data.len() as i64;
        if s.has(FIN) && fin <= window as i64 {
            self.fin_at = Some(s.seq.wrapping_add(s.data.len() as u32));
        }
        if !in_order {
            let key = self.received + at as u64;
            let known = self.pieces.get(&key).is_some_and(|p| p.len() >= data.len());
            let total: usize = self.pieces.values().map(Vec::len).sum();
            if !known && !data.is_empty() && self.pieces.len() < MAX_PIECES && total + data.len() <= 2 * RECEIVE_BUFFER {
                self.pieces.insert(key, data.to_vec());
            }
            return true; // tells the other side what is missing
        }
        self.append(data);
        let mut filled = false;
        while let Some(piece) = self.pieces.first_entry().filter(|p| *p.key() <= self.received) {
            let (key, piece) = piece.remove_entry();
            self.append(piece.get((self.received - key) as usize..).unwrap_or(&[]));
            filled = true;
        }
        if self.fin_at == Some(self.rcv) {
            self.rcv = self.rcv.wrapping_add(1);
            if before(self.edge, self.rcv) {
                self.edge = self.rcv;
            }
            self.peer_fin = true;
            // Have we sent ours already?
            self.passive = !self.finish || self.max.wrapping_sub(self.una) as usize <= self.outgoing.len() && !self.fin_acked;
            self.pieces.clear();
            self.changed = true;
        }
        self.unacknowledged += 1;
        self.unacknowledged >= 2 || filled || self.peer_fin || data.len() < s.data.len()
    }
    fn append(&mut self, data: &[u8]) {
        self.incoming.extend(data);
        self.rcv = self.rcv.wrapping_add(data.len() as u32);
        self.received += data.len() as u64;
        self.changed |= !data.is_empty();
    }
    /// How much further the other side could send than it knows
    fn new_room(&self) -> usize {
        let promised = self.edge.wrapping_sub(self.rcv) as usize;
        (RECEIVE_BUFFER - self.incoming.len()).saturating_sub(promised)
    }

    // --- What leaves

    /// Our number `seq`, and `len` bytes of `outgoing` from `at`
    fn segment(&mut self, seq: u32, flags: u8, at: usize, len: usize) -> Packet {
        // In large steps, or else tiny segments would fill tiny gaps.
        let room = self.new_room();
        if room >= self.mss.min(RECEIVE_BUFFER / 2) {
            self.edge = self.edge.wrapping_add(room as u32);
        }
        let window = self.edge.wrapping_sub(self.rcv);
        self.unacknowledged = 0;
        let mut options = [2, 4, 0, 0, 1, 3, 3, SHIFT];
        put(&mut options, 2, &(self.mss as u16).to_be_bytes());
        // Scaling only works if both offer it.
        let (window, options) = match (flags & SYN != 0, self.shift) {
            (true, 0) => (window, &options[..4]),
            (true, _) => (window, &options[..]),
            (false, shift) => (window >> shift, &[][..]),
        };
        let (a, b) = self.outgoing.as_slices();
        let first = at.min(a.len())..(at + len).min(a.len());
        let second = at.max(a.len()) - a.len()..(at + len).max(a.len()) - a.len();
        let header = Header {
            from: self.local,
            to: self.remote,
            seq,
            ack: self.rcv,
            flags,
            window: window.min(0xFFFF) as u16,
        };
        write(&header, options, [&a[first], &b[second]])
    }
    fn acknowledge(&mut self) -> Packet {
        self.segment(self.position(), ACK, 0, 0)
    }
    /// The number for segments without data: what we have sent last, but not
    /// beyond the window, where the other side would ignore it
    fn position(&self) -> u32 {
        let end = self.una.wrapping_add(self.window);
        if self.is_open() && before(end, self.max) { end } else { self.max }
    }
    /// The answer to a segment that may be forged: if the other side is who it
    /// claims to be, it will react properly to this.
    fn challenge(&mut self, now: Time) -> Option<Packet> {
        let second = now / 1000;
        if self.challenges.1 != second {
            self.challenges = (0, second);
        }
        self.challenges.0 += 1;
        (self.challenges.0 <= MAX_CHALLENGES).then(|| self.acknowledge())
    }

    /// The next segment that may be sent now. Call this until there is none.
    pub fn output(&mut self, now: Time) -> Option<Packet> {
        let packet = match self.phase {
            SynSent | SynReceived if self.nxt == self.una => {
                let flags = if self.phase == SynSent { SYN } else { SYN | ACK };
                self.sent(now, 1);
                Some(self.segment(self.una, flags, 0, 0))
            }
            Open => self.output_data(now),
            _ => None,
        };
        if packet.is_none() && self.unacknowledged > 0 && matches!(self.phase, Open | TimeWait) {
            return Some(self.acknowledge());
        }
        // Whatever is left has to go on at some time, even if nothing arrives.
        let left = self.una != self.max || !self.outgoing.is_empty() || self.finish && !self.fin_acked;
        if self.timer.is_none() && self.phase != Closed && left {
            self.timer = Some(now + self.patience());
        }
        packet
    }
    fn output_data(&mut self, now: Time) -> Option<Packet> {
        let total = self.outgoing.len();
        if core::mem::take(&mut self.resend) {
            // Nothing that has not been sent before
            let sent = self.max.wrapping_sub(self.una) as usize;
            let len = total.min(self.mss).min(sent);
            let flags = if sent > total { self.flags(len) } else { ACK };
            self.timing = None;
            self.timer = Some(now + self.patience());
            return (sent > 0).then(|| self.segment(self.una, flags, 0, len));
        }
        let at = self.nxt.wrapping_sub(self.una) as usize;
        if at > total || self.fin_acked {
            return None; // even the end has been sent
        }
        let (left, window) = (total - at, self.window as usize);
        let mut len = left.min(self.mss).min(window.min(self.congestion).saturating_sub(at));
        if core::mem::take(&mut self.probe) {
            len = len.max(left.min(1));
        }
        // No tiny segments only because there is a tiny gap in the window
        let worth = len == self.mss || len == left || at == 0 || len >= self.max_window as usize / 2;
        let end = self.finish && len == left;
        if !(len > 0 && worth || end) {
            return None;
        }
        let (seq, flags) = (self.nxt, self.flags(at + len));
        self.sent(now, len as u32 + end as u32);
        Some(self.segment(seq, flags, at, len))
    }
    /// For a segment that ends after `end` bytes of `outgoing`
    fn flags(&self, end: usize) -> u8 {
        match end == self.outgoing.len() {
            true if self.finish => ACK | PSH | FIN,
            true => ACK | PSH,
            false => ACK,
        }
    }
    fn sent(&mut self, now: Time, count: u32) {
        // Only what is sent for the first time can be measured.
        if self.timing.is_none() && self.nxt == self.max {
            self.timing = Some((self.nxt.wrapping_add(count), now));
        }
        self.nxt = self.nxt.wrapping_add(count);
        if before(self.max, self.nxt) {
            self.max = self.nxt;
        }
        self.timer.get_or_insert(now + self.patience());
    }

    pub fn next_event(&self) -> Option<Time> {
        self.timer.into_iter().chain(self.deadline).min()
    }
    /// Call this when `next_event` has come, and then `output`.
    pub fn poll(&mut self, now: Time) {
        if self.deadline.is_some_and(|t| t <= now) {
            // Once our part has arrived, the other side has had time enough.
            self.deadline = Some(now + LINGER);
            if self.fin_acked && self.phase == Open {
                self.phase = Closed;
            }
        }
        if self.timer.is_none_or(|t| t > now) {
            return;
        }
        self.timer = None;
        if self.phase == TimeWait {
            self.phase = Closed;
            return;
        }
        self.tries += 1;
        self.backoff += 1;
        if self.tries > if self.is_open() { TRIES } else { OPENING_TRIES } {
            return self.fail(Errno::TimedOut);
        }
        if self.is_open() {
            if self.window > 0 {
                self.slow_down();
                self.congestion = self.mss;
            }
            self.probe = self.window == 0;
            (self.recovering, self.resend, self.duplicates, self.recover) = (false, false, 0, self.max);
        }
        (self.nxt, self.timing) = (self.una, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::net::Ipv4Addr;

    const A: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
    const B: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
    /// The SYN of a Linux program: MSS 1460, selective acknowledgements,
    /// timestamps, and windows in units of 128
    const LINUX: [u8; 40] = [
        0xA3, 0x1C, 0, 80, 0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0, 0xA0, 2, 0xFA, 0xF0, 0x24, 0xE0, 0, 0, //
        2, 4, 5, 0xB4, 4, 2, 8, 10, 1, 2, 3, 4, 0, 0, 0, 0, 1, 3, 3, 7,
    ];

    fn parse(data: &[u8]) -> Option<Segment<'_>> {
        Segment::parse(&Ip { from: B, to: A, protocol: TCP, data })
    }

    #[test]
    fn real_handshake() {
        let s = parse(&LINUX).unwrap();
        assert_eq!((s.from.port(), s.to.port(), s.seq, s.flags, s.window), (41756, 80, 0x1234_5678, SYN, 64240));
        assert_eq!((s.mss, s.scale, s.data.len()), (Some(1460), Some(7), 0));
        for i in 0..40 {
            let mut damaged = LINUX;
            damaged[i] ^= 0x10;
            assert!(parse(&damaged).is_none(), "byte {i}");
            assert!(parse(&LINUX[..i]).is_none(), "{i} bytes");
        }
        let mut c = Connection::answer(&s, 0xFFFF_FFFF, 1460);
        let p = c.output(0).unwrap();
        let expected = [
            0, 80, 0xA3, 0x1C, 0xFF, 0xFF, 0xFF, 0xFF, 0x12, 0x34, 0x56, 0x79, 0x70, 0x12, 0xFF, 0xFF, 0, 0, 0, 0, //
            2, 4, 5, 0xB4, 1, 3, 3, 2,
        ];
        assert_eq!(p[HEAD..HEAD + 16], expected[..16]);
        assert_eq!(p[HEAD + 18..], expected[18..]);
        assert_eq!(checksum_between(A, B, TCP, &p[HEAD..]), 0);
        assert!(c.output(0).is_none());
        assert_eq!(c.next_event(), Some(FIRST_TIMEOUT));
    }

    #[test]
    fn odd_options() {
        // A length of 0, of 1, and one beyond the end must not stop the parser.
        for options in [[2, 0, 5, 0xB4], [2, 1, 5, 0xB4], [2, 40, 5, 0xB4], [1, 1, 1, 2], [1, 3, 2, 3]] {
            let h = Header { from: SocketAddrV4::new(B, 1), to: SocketAddrV4::new(A, 2), seq: 0, ack: 0, flags: SYN, window: 9 };
            let p = write(&h, &options, [&[], &[]]);
            let s = parse(&p[HEAD..]).unwrap();
            assert_eq!((s.mss, s.scale), (None, None), "{options:?}");
        }
    }
}
