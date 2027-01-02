//! Stacks on a simulated network that loses, repeats, delays, reorders and
//! damages frames. All of it follows from a seed, so a failure can be repeated.
use abi::Errno;
use netstack::{Ipv4Addr, SocketAddrV4, Stack};
use std::{cell::Cell, collections::BTreeMap, rc::Rc};

/// xorshift64*
#[derive(Clone)]
struct Rng(Rc<Cell<u64>>);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(Rc::new(Cell::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)))
    }
    fn next(&self) -> u64 {
        let mut x = self.0.get();
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0.set(x);
        x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16
    }
    fn below(&self, n: u64) -> u64 {
        self.next() % n
    }
    fn percent(&self, p: u64) -> bool {
        self.below(100) < p
    }
}

/// What happens to frames, in percent, and how many milliseconds they take
#[derive(Clone, Copy, Default)]
struct Trouble {
    loss: u64,
    twice: u64,
    damage: u64,
    delay: u64,
    /// At most this much more, so that they overtake each other
    jitter: u64,
}
const BAD: Trouble = Trouble { loss: 5, twice: 3, damage: 3, delay: 10, jitter: 30 };

const ROUTER: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 1);
const ROUTER_MAC: [u8; 6] = [2, 0, 0, 0, 0, 9];
fn mac(i: usize) -> [u8; 6] {
    [2, 0, 0, 0, 0, i as u8 + 1]
}
fn host(i: usize) -> Ipv4Addr {
    Ipv4Addr::new(10, 0, 0, 10 + i as u8)
}

struct Net {
    now: u64,
    rng: Rng,
    trouble: Trouble,
    stacks: [Stack; 2],
    /// By time of arrival
    frames: BTreeMap<(u64, u64), (usize, Vec<u8>)>,
    count: u64,
    /// The router answers DHCP and DNS.
    router: bool,
    /// Some frames that have been sent
    sample: Vec<Vec<u8>>,
}

fn sum(parts: &[&[u8]]) -> [u8; 2] {
    let all = parts.concat();
    let mut s: u32 = all.chunks(2).map(|c| (c[0] as u32) << 8 | *c.get(1).unwrap_or(&0) as u32).sum();
    while s >> 16 != 0 {
        s = (s & 0xFFFF) + (s >> 16);
    }
    (!(s as u16)).to_be_bytes()
}
/// A complete frame with an IPv4 packet; fills in the checksum at `check`
fn frame(from: Ipv4Addr, to: Ipv4Addr, to_mac: [u8; 6], protocol: u8, mut data: Vec<u8>, check: usize) -> Vec<u8> {
    let len = (data.len() as u16).to_be_bytes();
    let c = sum(&[&from.octets(), &to.octets(), &[0, protocol], &len, &data]);
    data[check..check + 2].copy_from_slice(&c);
    let total = (data.len() as u16 + 20).to_be_bytes();
    let mut ip = vec![0x45, 0, total[0], total[1], 0, 1, 0, 0, 64, protocol, 0, 0];
    ip.extend(from.octets());
    ip.extend(to.octets());
    let c = sum(&[&ip]);
    ip[10..12].copy_from_slice(&c);
    [&to_mac[..], &ROUTER_MAC, &[8, 0], &ip, &data].concat()
}
fn udp_frame(from: SocketAddrV4, to: SocketAddrV4, to_mac: [u8; 6], data: &[u8]) -> Vec<u8> {
    let len = (data.len() as u16 + 8).to_be_bytes();
    let head = [from.port().to_be_bytes(), to.port().to_be_bytes(), len, [0; 2]].concat();
    frame(*from.ip(), *to.ip(), to_mac, 17, [&head, data].concat(), 6)
}

impl Net {
    fn new(seed: u64, trouble: Trouble) -> Self {
        println!("seed {seed}");
        let rng = Rng::new(seed);
        // Half of them have sequence numbers that soon start again at 0.
        let random = |rng: Rng| Box::new(move || rng.next() as u32 | if seed % 2 == 0 { 0 } else { 0xFFFF_0000 });
        let stacks = [Stack::new(random(rng.clone())), Stack::new(random(rng.clone()))];
        let mut n = Self { now: 0, rng, trouble, stacks, frames: BTreeMap::new(), count: 0, router: true, sample: Vec::new() };
        for i in 0..2 {
            n.stacks[i].set_link(0, mac(i), true);
        }
        n
    }
    /// With addresses, which takes some seconds
    fn ready(seed: u64, trouble: Trouble) -> Self {
        let mut n = Self::new(seed, trouble);
        n.until(600_000, |n| n.stacks.iter().all(|s| s.config().is_some()).then_some(()));
        for i in 0..2 {
            let c = n.stacks[i].config().unwrap();
            assert_eq!((c.address, c.gateway, &c.dns), (host(i), Some(ROUTER), &vec![ROUTER]));
        }
        n
    }
    fn deliver(&mut self, to: usize, mut frame: Vec<u8>) {
        let t = self.trouble;
        if self.sample.len() < 400 {
            self.sample.push(frame.clone());
        }
        // ARP relies on the checksum of Ethernet, which is not simulated.
        if self.rng.percent(t.damage) && frame[13] == 0 {
            let at = self.rng.below(frame.len() as u64) as usize;
            frame[at] ^= 1 << self.rng.below(8);
        }
        for _ in 0..1 + self.rng.percent(t.twice) as u32 {
            if !self.rng.percent(t.loss) {
                let at = self.now + t.delay + self.rng.below(t.jitter + 1);
                self.count += 1;
                self.frames.insert((at, self.count), (to, frame.clone()));
            }
        }
    }
    fn exchange(&mut self) {
        for i in 0..2 {
            loop {
                self.stacks[i].poll(self.now);
                let out: Vec<_> = std::iter::from_fn(|| self.stacks[i].transmit()).collect();
                if out.is_empty() {
                    break;
                }
                for f in out {
                    assert!((14..=1514).contains(&f.len()));
                    assert_eq!(f[6..12], mac(i));
                    let to = |m: [u8; 6]| f[..6] == m || f[..6] == [0xFF; 6];
                    if to(mac(1 - i)) {
                        self.deliver(1 - i, f.clone());
                    }
                    if to(ROUTER_MAC) && self.router {
                        self.route(i, &f);
                    }
                }
            }
        }
    }
    /// Go on to the next event, but not beyond `end`.
    fn step(&mut self, end: u64) {
        self.exchange();
        let next = self.stacks.iter().filter_map(Stack::next_event).chain(self.frames.keys().next().map(|k| k.0)).min();
        self.now = next.unwrap_or(end).clamp(self.now, end);
        while let Some(f) = self.frames.first_entry().filter(|f| f.key().0 <= self.now) {
            let (to, frame) = f.remove();
            self.stacks[to].receive_frame(self.now, &frame);
        }
        self.exchange();
    }
    #[track_caller]
    fn until<R>(&mut self, limit: u64, mut f: impl FnMut(&mut Self) -> Option<R>) -> R {
        let end = self.now + limit;
        for _ in 0..3_000_000 {
            if let Some(r) = f(self) {
                return r;
            }
            // `f` may have something to do even if nothing happens here.
            self.step(self.now + 10);
            assert!(self.now <= end, "took too long");
        }
        panic!("runs in circles at {} ms", self.now);
    }
    fn run(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.step(end);
        }
    }

    /// The router: ARP, DHCP and DNS
    fn route(&mut self, from: usize, f: &[u8]) {
        if f[12..14] == [8, 6] {
            if f[20..22] == [0, 1] && f[38..42] == ROUTER.octets() {
                let mut a = [&mac(from)[..], &ROUTER_MAC, &[8, 6, 0, 1, 8, 0, 6, 4, 0, 2], &ROUTER_MAC, &ROUTER.octets()].concat();
                a.extend_from_slice(&f[22..32]);
                self.deliver(from, a);
            }
            return;
        }
        if f[23] != 17 {
            return;
        }
        let (port, data) = (u16::from_be_bytes([f[34], f[35]]), &f[42..]);
        match f[37] {
            67 => {
                let kind = match data[242] {
                    1 => 2,
                    _ => 5,
                };
                let mut m = data[..240].to_vec();
                m[0] = 2;
                m[16..20].copy_from_slice(&host(from).octets());
                m.extend([53, 1, kind, 54, 4, 10, 0, 0, 1, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 0, 1, 6, 4, 10, 0, 0, 1]);
                m.extend([51, 4, 0, 0, 14, 16, 255]); // an hour
                let to = SocketAddrV4::new(host(from), 68);
                self.deliver(from, udp_frame(SocketAddrV4::new(ROUTER, 67), to, mac(from), &m));
            }
            53 => {
                let mut m = data.to_vec();
                m[2] = 0x81;
                if m.windows(4).any(|w| w == b"none") {
                    m[3] = 0x83;
                } else {
                    (m[3], m[7]) = (0x80, 1);
                    m.extend([0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
                    m.extend(host(1).octets());
                }
                let to = SocketAddrV4::new(host(from), port);
                self.deliver(from, udp_frame(SocketAddrV4::new(ROUTER, 53), to, mac(from), &m));
            }
            _ => {}
        }
    }

    /// A connection from 0 to 1: (its id there, its id here)
    #[track_caller]
    fn connection(&mut self, port: u16) -> (u64, u64) {
        let (listener, _) = self.stacks[1].listen(at(1, port)).unwrap();
        let client = self.stacks[0].connect(at(1, port)).unwrap();
        let server = self.until(200_000, |n| {
            if let Err(e) = n.stacks[0].send(n.now, client, at(1, 1), &[]) {
                assert_eq!(e, Errno::Busy);
            }
            n.stacks[1].accept(listener).ok()
        });
        assert_eq!(*server.1.ip(), host(0));
        let now = self.now;
        self.stacks[1].close(now, listener);
        (client, server.0)
    }
}
fn at(i: usize, port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(host(i), port)
}
const NOBODY: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0);

fn byte(direction: usize, i: usize) -> u8 {
    (i * 7 + i / 251 + i / 65521 + direction * 91) as u8
}
/// One side of a transfer in both directions
struct Side {
    id: u64,
    direction: usize,
    sent: usize,
    received: usize,
    finished: bool,
    ended: bool,
}
impl Side {
    fn new(id: u64, direction: usize) -> Self {
        Self { id, direction, sent: 0, received: 0, finished: false, ended: false }
    }
    /// Read and write pieces of random size, as far as possible.
    fn work(&mut self, s: &mut Stack, now: u64, rng: &Rng, total: usize) {
        let mut buf = vec![0; 40_000];
        while self.sent < total {
            let n = (1 + rng.below(30_000) as usize).min(total - self.sent);
            (0..n).for_each(|i| buf[i] = byte(self.direction, self.sent + i));
            match s.send(now, self.id, NOBODY, &buf[..n]) {
                Ok(n) => self.sent += n,
                Err(e) => {
                    assert_eq!(e, Errno::Busy);
                    break;
                }
            }
        }
        if self.sent == total && !self.finished {
            s.finish(self.id).unwrap();
            self.finished = true;
        }
        while !self.ended {
            let n = 1 + rng.below(40_000) as usize;
            match s.receive(self.id, &mut buf[..n]) {
                Ok((0, _)) => self.ended = true,
                Ok((n, _)) => {
                    let wrong = (0..n).find(|&i| buf[i] != byte(1 - self.direction, self.received + i));
                    assert_eq!(wrong, None, "after {} bytes", self.received);
                    self.received += n;
                }
                Err(e) => {
                    assert_eq!(e, Errno::Busy);
                    break;
                }
            }
        }
    }
}
/// Transfer this much in each direction; returns how long it took.
fn transfer(n: &mut Net, port: u16, totals: [usize; 2], mut meanwhile: impl FnMut(&mut Net, usize)) -> u64 {
    let (a, b) = n.connection(port);
    let mut sides = [Side::new(a, 0), Side::new(b, 1)];
    let start = n.now;
    n.until(3_600_000, |n| {
        for (i, s) in sides.iter_mut().enumerate() {
            s.work(&mut n.stacks[i], n.now, &n.rng, totals[i]);
        }
        meanwhile(n, sides[1].received);
        sides.iter().all(|s| s.ended && s.finished).then_some(())
    });
    assert_eq!((sides[0].received, sides[1].received), (totals[1], totals[0]));
    let took = n.now - start;
    for (i, s) in sides.iter().enumerate() {
        let now = n.now;
        n.stacks[i].close(now, s.id);
    }
    took
}

#[test]
fn a_good_network_is_used_well() {
    let mut n = Net::ready(1, Trouble { delay: 5, ..Trouble::default() });
    let took = transfer(&mut n, 80, [8 << 20, 0], |_, _| {});
    // One window of 128 KiB for each round trip of 10 ms would take 640 ms.
    assert!(took < 1500, "{took} ms");
    let took = transfer(&mut n, 81, [4 << 20, 4 << 20], |_, _| {});
    assert!(took < 1500, "{took} ms");
}

#[test]
fn a_bad_network_damages_nothing() {
    for seed in 0..40 {
        let mut n = Net::ready(seed, BAD);
        transfer(&mut n, 80, [300_000, 200_000], |_, _| {});
    }
}

#[test]
fn single_troubles() {
    let none = Trouble { delay: 10, ..Trouble::default() };
    let troubles = [
        Trouble { loss: 30, ..none },
        Trouble { twice: 100, ..none },
        Trouble { damage: 30, ..none },
        Trouble { jitter: 200, ..none },
        Trouble { loss: 1, ..none },
        Trouble { delay: 1500, ..none }, // longer than the first timeout
    ];
    for (i, t) in troubles.into_iter().enumerate() {
        for seed in 0..4 {
            let mut n = Net::ready(100 * i as u64 + seed, t);
            let took = transfer(&mut n, 80, [200_000, 50_000], |_, _| {});
            println!("trouble {i}: {took} ms");
            assert!(i != 4 || took < 10_000, "a few lost segments should cost little: {took} ms");
        }
    }
}

#[test]
fn finishing_in_every_order() {
    for seed in 0..200 {
        let trouble = if seed % 4 < 2 { Trouble { delay: 10, ..Trouble::default() } } else { BAD };
        let mut n = Net::ready(seed, trouble);
        let (a, b) = n.connection(80);
        let start = n.now;
        // Each finishes at some time around one round trip.
        let times = [0, 1].map(|_| start + n.rng.below(60));
        let (mut done, mut ended) = ([false; 2], [false; 2]);
        n.until(300_000, |n| {
            for (i, id) in [a, b].into_iter().enumerate() {
                if n.now >= times[i] && !done[i] {
                    assert_eq!(n.stacks[i].send(n.now, id, NOBODY, b"bye"), Ok(3));
                    n.stacks[i].finish(id).unwrap();
                    done[i] = true;
                }
                let mut buf = [0; 10];
                match n.stacks[i].receive(id, &mut buf) {
                    Ok((0, _)) => ended[i] = true,
                    Ok((len, _)) => assert_eq!(&buf[..len], b"bye"),
                    Err(e) => assert_eq!(e, Errno::Busy),
                }
            }
            (ended == [true; 2]).then_some(())
        });
        assert_eq!(n.stacks[0].send(n.now, a, NOBODY, b"more"), Err(Errno::PeerGone));
        // Long after, neither of them should have anything left to do.
        n.run(400_000);
        for (i, id) in [a, b].into_iter().enumerate() {
            assert_eq!(n.stacks[i].receive(id, &mut [0; 10]), Ok((0, None)));
            n.stacks[i].close(n.now, id);
        }
        n.exchange();
        let next = n.stacks.iter().filter_map(Stack::next_event).min().unwrap();
        assert!(next > n.now + 100_000, "something is left behind"); // only the leases
    }
}

#[test]
fn closing_with_unread_data_resets() {
    let mut n = Net::ready(3, Trouble::default());
    let (a, b) = n.connection(80);
    n.stacks[0].send(n.now, a, NOBODY, b"hello").unwrap();
    n.run(10);
    n.stacks[1].close(n.now, b);
    n.run(10);
    assert_eq!(n.stacks[0].receive(a, &mut [0; 10]), Err(Errno::PeerGone));
    // Data for a program that has gone
    let (a, b) = n.connection(80);
    n.stacks[1].close(n.now, b);
    n.run(10);
    n.stacks[0].send(n.now, a, NOBODY, b"hello").unwrap();
    n.run(10);
    assert_eq!(n.stacks[0].send(n.now, a, NOBODY, b"hello"), Err(Errno::PeerGone));
}

#[test]
fn a_program_that_does_not_read() {
    for (seed, trouble) in [(0, Trouble { delay: 5, ..Trouble::default() }), (1, BAD), (2, BAD), (3, BAD)] {
        let mut n = Net::ready(seed, trouble);
        let (a, b) = n.connection(80);
        let mut sides = [Side::new(a, 0), Side::new(b, 1)];
        let total = 1_000_000;
        // Both send, and neither reads for half an hour.
        let mut buf = vec![0; 10_000];
        for (i, s) in sides.iter_mut().enumerate() {
            for _ in 0..200 {
                while s.sent + buf.len() < total {
                    (0..buf.len()).for_each(|k| buf[k] = byte(i, s.sent + k));
                    let Ok(len) = n.stacks[i].send(n.now, s.id, NOBODY, &buf) else { break };
                    s.sent += len;
                }
                n.run(100);
            }
            assert!((250_000..=256 << 10).contains(&s.sent), "{} bytes taken", s.sent);
        }
        n.run(1_800_000);
        n.until(600_000, |n| {
            for (i, s) in sides.iter_mut().enumerate() {
                s.work(&mut n.stacks[i], n.now, &n.rng, total);
            }
            sides.iter().all(|s| s.ended).then_some(())
        });
        assert!(sides.iter().all(|s| s.received == total));
    }
}

#[test]
fn nobody_there() {
    let mut n = Net::ready(5, Trouble::default());
    let open = |n: &mut Net, to| {
        let id = n.stacks[0].connect(to).unwrap();
        n.until(300_000, |n| n.stacks[0].send(n.now, id, NOBODY, &[]).err().filter(|&e| e != Errno::Busy))
    };
    assert_eq!(open(&mut n, at(1, 9)), Errno::Refused);
    assert_eq!(open(&mut n, at(7, 9)), Errno::TimedOut);
    // The other side disappears in the middle.
    let (a, _) = n.connection(80);
    n.stacks[1].set_link(n.now, mac(1), false);
    n.stacks[0].send(n.now, a, NOBODY, b"hello").unwrap();
    n.until(400_000, |n| (n.stacks[0].receive(a, &mut [0; 9]) == Err(Errno::TimedOut)).then_some(()));
}

#[test]
fn a_new_driver_does_not_end_connections() {
    let mut n = Net::ready(6, Trouble { delay: 1, ..Trouble::default() });
    let mut gone = 0;
    let mut back = None;
    transfer(&mut n, 80, [3_000_000, 3_000_000], |n, received| {
        if received > 500_000 * (gone + 1) && back.is_none() && gone < 4 {
            n.stacks[0].set_link(n.now, mac(0), false);
            gone += 1;
            back = Some(n.now + 300 * gone as u64);
        } else if back.is_some_and(|t| n.now >= t) {
            n.stacks[0].set_link(n.now, mac(0), true);
            back = None;
        }
    });
    assert_eq!(gone, 4);
}

#[test]
fn the_address_expires() {
    let mut n = Net::ready(7, Trouble::default());
    let (a, _) = n.connection(80);
    n.run(20 * 3_600_000);
    assert!(n.stacks[0].config().is_some(), "should have been renewed");
    assert_eq!(n.stacks[0].receive(a, &mut [0; 9]), Err(Errno::Busy));
    n.router = false;
    n.run(3_600_001);
    assert!(n.stacks[0].config().is_none());
    assert_eq!(n.stacks[0].receive(a, &mut [0; 9]), Err(Errno::Unreachable));
    assert_eq!(n.stacks[0].connect(at(1, 80)), Err(Errno::Unreachable));
    n.router = true;
    n.until(100_000, |n| n.stacks[0].config().cloned());
}

#[test]
fn names_datagrams_and_echoes() {
    for seed in 0..20 {
        let mut n = Net::ready(seed, Trouble { damage: 0, ..BAD });
        let find = |n: &mut Net, name: &str| {
            let id = n.stacks[0].resolve(n.now, name).unwrap();
            let mut buf = [0; 64];
            let r = n.until(60_000, |n| Some(n.stacks[0].receive(id, &mut buf)).filter(|r| *r != Err(Errno::Busy)));
            r.map(|(len, _)| buf[..len].to_vec())
        };
        assert_eq!(find(&mut n, "Example.com"), Ok(host(1).octets().to_vec()));
        assert_eq!(find(&mut n, "none.example.com"), Err(Errno::NotFound));
        assert_eq!(find(&mut n, "127.0.0.1"), Ok(vec![127, 0, 0, 1]));
        n.router = false;
        assert_eq!(find(&mut n, "example.com"), Ok(host(1).octets().to_vec()), "from the cache");
        assert_eq!(find(&mut n, "example.org"), Err(Errno::TimedOut));

        let (server, port) = n.stacks[1].udp(7).unwrap();
        let (client, from) = n.stacks[0].udp(0).unwrap();
        assert_eq!(port, 7);
        let mut buf = [0; 2000];
        let got = n.until(60_000, |n| {
            n.stacks[0].send(n.now, client, at(1, 7), &[5; 1472]).unwrap();
            n.now += 100;
            n.stacks[1].receive(server, &mut buf).ok()
        });
        assert_eq!((got, buf[..1472] == [5; 1472]), ((1472, Some(at(0, from))), true));
        assert_eq!(n.stacks[0].send(n.now, client, at(1, 7), &[5; 1473]), Err(Errno::TooBig));
        assert_eq!(n.stacks[1].udp(7), Err(Errno::Exists));

        let took = n.until(60_000, |n| {
            let ping = n.stacks[0].ping(n.now, host(1)).unwrap();
            n.run(100);
            n.stacks[0].receive(ping, &mut buf).ok()
        });
        assert_eq!(took.0, 8);
        assert!((20..=100).contains(&buf[0]), "{} ms", buf[0]);
    }
}

#[test]
fn without_a_card() {
    let rng = Rng::new(1);
    let mut s = Stack::new(Box::new(move || rng.next() as u32));
    s.poll(0);
    assert_eq!(s.next_event(), None, "should sleep");
    assert_eq!(s.connect(at(1, 80)), Err(Errno::Unreachable));
    assert_eq!(s.resolve(0, "example.com"), Err(Errno::Unreachable));
    let here = |port| SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let (listener, port) = s.listen(here(0)).unwrap();
    assert_eq!(s.listen(here(port)), Err(Errno::Exists));
    // Many more than there is room for, one after another
    let mut buf = vec![1; 200_000];
    for round in 0..500 {
        let a = s.connect(here(port)).unwrap();
        s.poll(round);
        let (b, _) = s.accept(listener).unwrap();
        assert!(s.take_changed().contains(&listener));
        let (mut sent, mut received) = (0, 0);
        while received < buf.len() {
            sent += s.send(round, a, NOBODY, &[1; 200_000][sent..]).unwrap_or(0);
            s.poll(round);
            received += s.receive(b, &mut buf[received..]).unwrap().0;
            s.poll(round);
        }
        assert!(buf.iter().all(|&b| b == 1));
        // In both orders
        for id in if round % 2 == 0 { [a, b] } else { [b, a] } {
            s.close(round, id);
            s.poll(round);
        }
    }
    let all: Vec<_> = (0..200).map_while(|_| s.connect(here(port)).ok()).collect();
    assert_eq!(all.len(), 128, "only programs' own connections count");
    assert_eq!(s.connect(here(port)), Err(Errno::Quota));
}

/// A segment from host 0 to host 1
fn segment(from: SocketAddrV4, to: SocketAddrV4, seq: u32, ack: u32, flags: u8, data: &[u8]) -> Vec<u8> {
    let mut t = [from.port().to_be_bytes(), to.port().to_be_bytes()].concat();
    t.extend(seq.to_be_bytes());
    t.extend(ack.to_be_bytes());
    t.extend([0x50, flags, 0xFF, 0xFF, 0, 0, 0, 0]);
    t.extend(data);
    frame(*from.ip(), *to.ip(), mac(1), 6, t, 16)
}

#[test]
fn forged_segments() {
    for seed in 0..4 {
        let mut n = Net::ready(seed, Trouble { delay: 2, ..Trouble::default() });
        let mut forged = 0;
        transfer(&mut n, 80, [2_000_000, 100_000], |n, _| {
            // The addresses are known, and the numbers are guesses.
            let Some(real) = n.sample.iter().rev().find(|f| f[23] == 6 && f[13] == 0 && f[36..38] == [0, 80]) else { return };
            let port = u16::from_be_bytes([real[34], real[35]]);
            for _ in 0..50 {
                let (seq, ack, flags) = (n.rng.next() as u32, n.rng.next() as u32, n.rng.next() as u8 & 0x1F);
                let f = segment(at(0, port), at(1, 80), seq, ack, flags, b"forged");
                n.stacks[1].receive_frame(n.now, &f);
                forged += 1;
            }
        });
        assert!(forged > 1000, "{forged}");
    }
}

#[test]
fn a_reset_has_to_be_exact() {
    let mut n = Net::ready(8, Trouble::default());
    let (_, b) = n.connection(80);
    // The last segment of the handshake has both numbers.
    let real = n.sample.iter().rev().find(|f| f[23] == 6 && f[30..34] == host(1).octets()).unwrap().clone();
    let number = |at: usize| u32::from_be_bytes(real[at..at + 4].try_into().unwrap());
    let (from, seq, ack) = (at(0, u16::from_be_bytes([real[34], real[35]])), number(38), number(42));
    for (flags, seq) in [(4, seq.wrapping_add(1)), (4, seq.wrapping_sub(1)), (2, seq), (2, seq.wrapping_add(9)), (0x14, seq ^ 1 << 31)] {
        n.stacks[1].receive_frame(n.now, &segment(from, at(1, 80), seq, ack, flags, &[]));
        n.run(1);
        assert_eq!(n.stacks[1].receive(b, &mut [0; 9]), Err(Errno::Busy), "{flags} {seq}");
    }
    n.stacks[1].receive_frame(n.now, &segment(from, at(1, 80), seq, ack, 4, &[]));
    assert_eq!(n.stacks[1].receive(b, &mut [0; 9]), Err(Errno::PeerGone));
}

#[test]
fn a_flood_of_requests() {
    let mut n = Net::ready(9, Trouble::default());
    let (listener, _) = n.stacks[1].listen(at(1, 80)).unwrap();
    for i in 0..5000u32 {
        let from = SocketAddrV4::new(Ipv4Addr::from_bits(0x0A00_0100 + i), 1000);
        n.stacks[1].receive_frame(n.now, &segment(from, at(1, 80), i, 0, 2, &[]));
    }
    let a = n.stacks[0].connect(at(1, 80)).unwrap();
    n.until(100_000, |n| n.stacks[1].accept(listener).ok());
    assert_eq!(n.stacks[0].send(n.now, a, NOBODY, b"x"), Ok(1));
}

#[test]
fn garbage() {
    let mut n = Net::ready(10, BAD);
    transfer(&mut n, 80, [50_000, 50_000], |_, _| {});
    // All kinds of sockets, and all kinds of frames to start from
    let (a, b) = n.connection(80);
    n.stacks[1].listen(at(1, 81)).unwrap();
    n.stacks[1].udp(7).unwrap();
    n.stacks[1].ping(n.now, host(0)).unwrap();
    n.stacks[1].resolve(n.now, "example.com").unwrap();
    n.exchange();
    let _ = (a, b);
    let sample = core::mem::take(&mut n.sample);
    let rng = n.rng.clone();
    let mut out = 0;
    for i in 0..400_000u64 {
        let mut f = sample[rng.below(sample.len() as u64) as usize].clone();
        match rng.below(8) {
            0 => f.truncate(rng.below(f.len() as u64 + 1) as usize),
            1 => f = (0..rng.below(100)).map(|_| rng.next() as u8).collect(),
            _ => {}
        }
        for _ in 0..rng.below(5) {
            // Mostly in the headers
            let at = rng.below(if rng.percent(80) { 80 } else { 1500 }) as usize;
            if let Some(b) = f.get_mut(at) {
                *b = [0, 1, 0x7F, 0x80, 0xFF, rng.next() as u8][rng.below(6) as usize];
            }
        }
        if f.len() >= 6 && rng.percent(95) {
            f[..6].copy_from_slice(&mac(1));
        }
        // With correct checksums, or else nearly all would be dropped early
        if f.len() >= 34 && rng.percent(90) {
            let head = ((f[14] & 15) as usize * 4).clamp(20, f.len() - 14);
            f[24..26].fill(0);
            let c = sum(&[&f[14..14 + head]]);
            f[24..26].copy_from_slice(&c);
            let (rest, end) = (14 + head, (14 + u16::from_be_bytes([f[16], f[17]]) as usize).min(f.len()));
            let check = match f[23] {
                6 => 16,
                17 => 6,
                _ => 2,
            };
            if end >= rest + check + 2 {
                f[rest + check..][..2].fill(0);
                let len = ((end - rest) as u16).to_be_bytes();
                let pseudo = [&f[26..34], &[0, f[23]], &len].concat();
                let c = sum(&[if f[23] == 1 { &[] } else { &pseudo }, &f[rest..end]]);
                f[rest + check..][..2].copy_from_slice(&c);
            }
        }
        n.stacks[1].receive_frame(n.now, &f);
        if i % 16 == 0 {
            n.stacks[1].poll(n.now);
            let waiting = std::iter::from_fn(|| n.stacks[1].transmit()).count();
            assert!(waiting <= 128);
            out += waiting;
            n.now += rng.below(20);
        }
    }
    println!("{out} answers");
    assert!(out > 1000);
}
