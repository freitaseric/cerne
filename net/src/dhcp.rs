//! The client side of DHCP, as in RFC 2131: gets this computer an address and
//! keeps it.
//!
//! Does not check with ARP whether someone else uses the address already.
use crate::{wire::*, Random, Time};
use alloc::{vec, vec::Vec};
use core::net::Ipv4Addr;

pub const SERVER_PORT: u16 = 67;
pub const CLIENT_PORT: u16 = 68;
const MAX_DNS: usize = 3;
/// Shorter leases would only cause traffic.
const SHORTEST_LEASE: Time = 60_000;
/// At least this long between two attempts to extend a lease
const EXTEND_RETRY: Time = 60_000;

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

/// What a server has told us about the network
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Config {
    pub address: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// There is no link.
    Idle,
    Selecting,
    Requesting { address: Ipv4Addr, server: Ipv4Addr },
    Bound,
    /// Asking the same server for more time
    Renewing,
    /// Asking any server
    Rebinding,
    /// The link is back. Is this still the same network?
    Checking,
}
use State::*;

struct Lease {
    config: Config,
    server: Ipv4Addr,
    renew: Time,
    rebind: Time,
    end: Time,
}

pub struct Dhcp {
    state: State,
    /// Kept while the link is down, so that connections survive
    lease: Option<Lease>,
    /// Marks our requests and the answers to them
    id: u32,
    /// When the last request was sent
    asked: Time,
    tries: u32,
    next: Time,
}

/// A message for a server
pub struct Outgoing {
    pub from: Ipv4Addr,
    pub to: Ipv4Addr,
    pub data: Vec<u8>,
}

struct Answer {
    kind: u8,
    address: Ipv4Addr,
    server: Ipv4Addr,
    mask: Option<Ipv4Addr>,
    gateway: Option<Ipv4Addr>,
    dns: Vec<Ipv4Addr>,
    /// Seconds: of the lease, until it should be renewed, and until any server will do
    times: [Option<u32>; 3],
}

impl Dhcp {
    pub fn new() -> Self {
        Self { state: Idle, lease: None, id: 0, asked: 0, tries: 0, next: 0 }
    }
    pub fn config(&self) -> Option<&Config> {
        self.lease.as_ref().map(|l| &l.config)
    }
    pub fn link_up(&mut self, now: Time) {
        self.enter(if self.lease.is_some() { Checking } else { Selecting }, now);
    }
    pub fn link_down(&mut self) {
        self.state = Idle;
    }
    /// Forget the address, as it was for another card.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
    fn enter(&mut self, state: State, now: Time) {
        (self.state, self.tries, self.next) = (state, 0, now);
    }
    pub fn next_event(&self) -> Option<Time> {
        let end = self.lease.as_ref().map(|l| l.end);
        let next = (self.state != Idle).then_some(self.next);
        end.into_iter().chain(next).min()
    }

    /// The message that is due, if any
    pub fn poll(&mut self, now: Time, mac: Mac, random: &mut Random) -> Option<Outgoing> {
        if self.lease.as_ref().is_some_and(|l| l.end <= now) {
            self.lease = None;
            if self.state != Idle {
                self.enter(Selecting, now);
            }
        }
        if self.state == Idle || self.next > now {
            return None;
        }
        // Too many requests without an answer: start again.
        if self.tries == 4 && matches!(self.state, Requesting { .. } | Checking) {
            self.lease = None;
            self.enter(Selecting, now);
        }
        match &self.lease {
            Some(l) if self.state == Bound => self.enter(Renewing, l.renew.max(now)),
            Some(l) if self.state == Renewing && now >= l.rebind => self.enter(Rebinding, now),
            _ => {}
        }
        if self.tries == 0 && !matches!(self.state, Requesting { .. }) {
            self.id = random();
        }
        // 2, 4, 8... seconds, up to 64, and up to half a second more or less
        let wait = (2000 << self.tries.min(5)) - 500 + random() as Time % 1000;
        let extend = |until: Time| (until.saturating_sub(now) / 2).max(EXTEND_RETRY).min(until.saturating_sub(now));
        self.next = now + match (&self.lease, self.state) {
            (Some(l), Renewing) => extend(l.rebind),
            (Some(l), Rebinding) => extend(l.end),
            _ => wait,
        };
        self.tries += 1;
        self.asked = now;

        let current = self.config().map_or(Ipv4Addr::UNSPECIFIED, |c| c.address);
        let mut m = vec![0; 240];
        put(&mut m, 0, &[1, 1, 6, 0]);
        put(&mut m, 4, &self.id.to_be_bytes());
        put(&mut m, 12, &current.octets());
        put(&mut m, 28, &mac);
        put(&mut m, 236, &COOKIE);
        m.extend([53, 1, if self.state == Selecting { DISCOVER } else { REQUEST }]);
        if let Requesting { address, server } = self.state {
            m.extend([50, 4]);
            m.extend(address.octets());
            m.extend([54, 4]);
            m.extend(server.octets());
        }
        // What we want to know, and the largest message that we accept
        m.extend([55, 7, 1, 3, 6, 51, 54, 58, 59, 57, 2, 0x05, 0xDC, 255]);
        m.resize(300, 0); // some servers ignore shorter ones
        let to = match &self.lease {
            Some(l) if self.state == Renewing => l.server,
            _ => Ipv4Addr::BROADCAST,
        };
        Some(Outgoing { from: current, to, data: m })
    }

    pub fn input(&mut self, now: Time, mac: Mac, data: &[u8]) {
        let Some(a) = parse(data, self.id, mac) else { return };
        match (a.kind, self.state) {
            (OFFER, Selecting) if self.tries > 0 && is_host(a.address) => {
                self.enter(Requesting { address: a.address, server: a.server }, now);
            }
            (ACK, Requesting { server, .. }) if server != a.server => {}
            (ACK, Requesting { .. } | Renewing | Rebinding | Checking) if is_host(a.address) && self.tries > 0 => {
                let seconds = |s: u32| s as Time * 1000;
                let length = a.times[0].map_or(SHORTEST_LEASE, seconds).max(SHORTEST_LEASE);
                let rebind = a.times[2].map(seconds).filter(|&t| t < length).unwrap_or(length / 8 * 7);
                let renew = a.times[1].map(seconds).filter(|&t| t < rebind).unwrap_or(length / 2).min(rebind);
                let config = Config {
                    address: a.address,
                    mask: a.mask.unwrap_or(Ipv4Addr::new(255, 255, 255, 0)),
                    gateway: a.gateway.filter(|&g| is_host(g)),
                    dns: a.dns,
                };
                // The server counts from some time after this.
                let start = self.asked;
                self.lease =
                    Some(Lease { config, server: a.server, renew: start + renew, rebind: start + rebind, end: start + length });
                self.enter(Bound, start + renew);
            }
            (NAK, Requesting { .. } | Renewing | Rebinding | Checking) if self.tries > 0 => {
                self.lease = None;
                // Not at once, or a confused server would keep us busy.
                self.enter(Selecting, now + 1000);
            }
            _ => {}
        }
    }
}

const COOKIE: [u8; 4] = [99, 130, 83, 99];

/// Options in the fields for names, which large answers may use, are ignored.
fn parse(m: &[u8], id: u32, mac: Mac) -> Option<Answer> {
    if m.get(..4)? != [2, 1, 6, 0] || be32(m, 4)? != id || m.get(28..34)? != mac || m.get(236..240)? != COOKIE {
        return None;
    }
    let (mut kind, mut server) = (None, None);
    let mut a = Answer {
        kind: 0,
        address: address(m, 16)?,
        server: Ipv4Addr::UNSPECIFIED,
        mask: None,
        gateway: None,
        dns: Vec::new(),
        times: [None; 3],
    };
    let mut rest = &m[240..];
    while let Some((&code, after)) = rest.split_first() {
        match code {
            0 => {
                rest = after;
                continue;
            }
            255 => break,
            _ => {}
        }
        let (&len, after) = after.split_first()?;
        let (value, after) = after.split_at_checked(len as usize)?;
        match code {
            1 => a.mask = address(value, 0).filter(|m| m.to_bits().leading_ones() + m.to_bits().trailing_zeros() == 32),
            3 => a.gateway = address(value, 0),
            6 => a.dns = value.chunks_exact(4).filter_map(|c| address(c, 0)).filter(|&d| is_host(d)).take(MAX_DNS).collect(),
            51 => a.times[0] = be32(value, 0),
            53 => kind = value.first().copied(),
            54 => server = address(value, 0),
            58 => a.times[1] = be32(value, 0),
            59 => a.times[2] = be32(value, 0),
            _ => {}
        }
        rest = after;
    }
    (a.kind, a.server) = (kind?, server?);
    is_host(a.server).then_some(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAC: Mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    const ME: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
    const SERVER: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

    fn random() -> Random {
        Box::new(|| 0x1234_5678)
    }
    fn kind(o: &Outgoing) -> u8 {
        assert_eq!(o.data[240..242], [53, 1]);
        o.data[242]
    }
    /// An answer in the form that QEMU's server uses, for a lease of a day
    fn answer(kind: u8) -> Vec<u8> {
        let mut m = vec![0; 240];
        put(&mut m, 0, &[2, 1, 6, 0, 0x12, 0x34, 0x56, 0x78]);
        put(&mut m, 16, &[10, 0, 2, 15, 10, 0, 2, 2]);
        put(&mut m, 28, &MAC);
        put(&mut m, 236, &[0x63, 0x82, 0x53, 0x63]);
        m.extend([53, 1, kind, 54, 4, 10, 0, 2, 2, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2, 6, 4, 10, 0, 2, 3]);
        m.extend([51, 4, 0, 1, 0x51, 0x80, 255]);
        m
    }
    const DAY: Time = 86_400_000;

    fn bound() -> Dhcp {
        let (mut d, mut r) = (Dhcp::new(), random());
        assert!(d.poll(0, MAC, &mut r).is_none());
        d.link_up(0);
        let o = d.poll(0, MAC, &mut r).unwrap();
        assert_eq!((kind(&o), o.from, o.to), (DISCOVER, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST));
        assert_eq!(o.data[..12], [1, 1, 6, 0, 0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);
        d.input(5, MAC, &answer(ACK)); // not asked for
        assert_eq!(d.state, Selecting);
        d.input(5, MAC, &answer(OFFER));
        let o = d.poll(5, MAC, &mut r).unwrap();
        assert_eq!(kind(&o), REQUEST);
        assert_eq!(o.data[243..255], [50, 4, 10, 0, 2, 15, 54, 4, 10, 0, 2, 2]);
        assert!(d.config().is_none());
        d.input(9, MAC, &answer(ACK));
        let expected = Config { address: ME, mask: [255, 255, 255, 0].into(), gateway: Some(SERVER), dns: vec![[10, 0, 2, 3].into()] };
        assert_eq!(d.config(), Some(&expected));
        assert_eq!(d.next_event(), Some(5 + DAY / 2), "counts from the request");
        d
    }

    #[test]
    fn renews() {
        let (mut d, mut r) = (bound(), random());
        assert!(d.poll(DAY / 2 + 4, MAC, &mut r).is_none());
        let o = d.poll(DAY / 2 + 5, MAC, &mut r).unwrap();
        assert_eq!((kind(&o), o.from, o.to), (REQUEST, ME, SERVER));
        assert_eq!(o.data[12..16], ME.octets());
        d.input(DAY / 2 + 9, MAC, &answer(ACK));
        assert_eq!(d.next_event(), Some(DAY + 5));
    }

    #[test]
    fn asks_others_and_then_gives_up() {
        let (mut d, mut r) = (bound(), random());
        let (mut asked, mut others, mut now) = (0, 0, 0);
        while d.config().is_some() {
            let next = d.next_event().unwrap();
            assert!(next > now, "stuck at {now}");
            now = next;
            let Some(o) = d.poll(now, MAC, &mut r) else { continue };
            match (kind(&o), o.to) {
                (REQUEST, SERVER) => asked += 1,
                (REQUEST, Ipv4Addr::BROADCAST) => others += 1,
                other => assert_eq!((now, other), (DAY + 5, (DISCOVER, Ipv4Addr::BROADCAST))),
            }
        }
        assert_eq!(now, DAY + 5);
        assert!((3..20).contains(&asked) && (3..20).contains(&others), "{asked} {others}");
    }

    #[test]
    fn refusal_and_new_link() {
        let (mut d, mut r) = (bound(), random());
        // The link was gone for a moment: the address stays.
        d.link_down();
        assert!(d.poll(1000, MAC, &mut r).is_none() && d.config().is_some());
        d.link_up(2000);
        assert_eq!(d.poll(2000, MAC, &mut r).unwrap().to, Ipv4Addr::BROADCAST);
        d.input(2001, MAC, &answer(ACK));
        assert_eq!(d.state, Bound);
        // Another network refuses it.
        d.link_up(3000);
        d.poll(3000, MAC, &mut r).unwrap();
        d.input(3001, MAC, &answer(NAK));
        assert!(d.config().is_none());
        assert!(d.poll(3001, MAC, &mut r).is_none());
        assert_eq!(kind(&d.poll(4001, MAC, &mut r).unwrap()), DISCOVER);
        // A silent one is noticed, too.
        let mut d = bound();
        d.link_up(0);
        while d.config().is_some() {
            d.poll(d.next_event().unwrap(), MAC, &mut r);
        }
        assert!(d.asked < 60_000);
    }

    #[test]
    fn refuses_nonsense() {
        let good = answer(OFFER);
        assert!(parse(&good, 0x1234_5678, MAC).is_some());
        assert!(parse(&good, 0x1234_5679, MAC).is_none());
        assert!(parse(&good, 0x1234_5678, [0; 6]).is_none());
        for len in 0..good.len() - 7 {
            assert!(parse(&good[..len], 0x1234_5678, MAC).is_none() || len >= 249, "{len} bytes");
        }
        let mut odd_mask = good.clone();
        odd_mask[252] = 0;
        assert!(parse(&odd_mask, 0x1234_5678, MAC).unwrap().mask.is_none());
    }
}
