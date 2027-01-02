//! The other side: a client that sends and receives raw frames. Started by
//! tests/features/ethernet.py as `ethernet <what> dev:net0 [dev:net1]`.
use crate::HANG;
use alloc::{format, vec, vec::Vec};
use user::net::*;
use user::*;

const BROADCAST: [u8; 6] = [0xFF; 6];
const ME: [u8; 4] = [10, 0, 2, 15];
/// QEMU's own gateway, which answers ARP, DHCP and pings
const GATEWAY: [u8; 4] = [10, 0, 2, 2];
/// A type of frame that nobody else uses
const OURS: [u8; 2] = [0x88, 0xB5];
const PINGS: u16 = 1000;
const MANY: u32 = 5000;
/// More than a card has room for
const TOO_MANY: u32 = 3000;

pub fn main(args: &str) -> i64 {
    let (what, names) = args.split_once(' ').unwrap_or((args, ""));
    let (a, b) = names.split_once(' ').unwrap_or((names, ""));
    match what {
        "talk" => talk(a),
        "pair" => pair(a, b),
        "link" => link(a),
        "kill" => killing(a),
        "garbage" => garbage(a),
        "stuck" => stuck(a),
        "kill-later" => kill_later(names),
        "open" => drop(Card::open(a)),
        _ => {
            println!("This is a driver. The kernel starts it.");
            return 1;
        }
    }
    0
}

struct Card {
    fd: u64,
    /// Reading end
    pipe: u64,
    mac: [u8; 6],
    speed: u64,
    answer: Vec<u8>,
}

impl Card {
    /// Wait until the driver is there. Fails if it dies meanwhile.
    fn try_open(name: &str) -> Result<Self> {
        let fd = (0..1000)
            .find_map(|_| connect(name).inspect_err(|_| sleep_ms(5)).ok())
            .unwrap_or_else(|| panic!("no {name}"));
        let (pipe, writer) = pipe()?;
        let mut card = Self { fd, pipe, mac: [0; 6], speed: 0, answer: vec![0; MAX_MESSAGE] };
        let opened = card.ask(OPEN, writer);
        close(writer)?;
        opened.map(|_| card)
    }
    fn open(name: &str) -> Self {
        Self::try_open(name).unwrap()
    }
    /// Returns the length of the answer.
    fn ask(&mut self, op: u32, handle: u64) -> Result<usize> {
        let mut m = message(op, [0; 3], &mut self.answer, 0);
        m.handles[0] = handle;
        call(self.fd, &mut m, 3000)?;
        if m.op != 0 {
            return Err(Errno::from_raw(m.op as i64).unwrap());
        }
        (self.mac, self.speed) = (mac_from(m.args[0]), m.args[1]);
        Ok(m.len as usize)
    }
    fn send(&self, frame: &[u8]) -> Result<()> {
        let mut m = message(SEND, [0; 3], &mut [], 0);
        (m.data, m.len) = (frame.as_ptr() as u64, frame.len() as u64);
        call(self.fd, &mut m, 3000)?;
        if m.op == 0 { Ok(()) } else { Err(Errno::from_raw(m.op as i64).unwrap()) }
    }
    /// Frames that are there now, none if there are none
    fn receive(&mut self) -> Result<impl Iterator<Item = &[u8]>> {
        let len = self.ask(RECEIVE, NO_HANDLE)?;
        Ok(frames(&self.answer[..len]))
    }
    /// Everything that is there now, as `abi::net` asks for after news
    fn receive_all(&mut self, mut each: impl FnMut(&[u8])) {
        while self.receive().unwrap().map(&mut each).count() > 0 {}
    }
    /// Wait for news, as a network stack does. False if there are none in time.
    fn wait(&self, ms: u64) -> bool {
        let ready = poll(&mut [PollItem { fd: self.pipe, ready: 0 }], ms).unwrap() == 1;
        ready && read(self.pipe, &mut [0; 256]).unwrap() > 0
    }
    /// Receive until `wanted` has returned something.
    fn expect<T>(&mut self, what: &str, mut wanted: impl FnMut(&[u8]) -> Option<T>) -> T {
        let end = uptime_ms() + 5000;
        while uptime_ms() < end {
            self.wait(100);
            if let Some(found) = self.receive().unwrap().find_map(&mut wanted) {
                return found;
            }
        }
        panic!("no {what}");
    }
    fn counters(&mut self) -> Counters {
        assert_eq!(self.ask(STATUS, NO_HANDLE), Ok(Counters::SIZE));
        Counters::from_bytes(self.answer[..Counters::SIZE].try_into().unwrap())
    }
    /// Throw away what is there, until it stays quiet.
    fn drain(&mut self) {
        while self.wait(50) {
            self.receive_all(|_| {});
        }
    }
}
impl Drop for Card {
    fn drop(&mut self) {
        let _ = (close(self.fd), close(self.pipe));
    }
}

fn frame(to: [u8; 6], from: [u8; 6], kind: [u8; 2], contents: &[&[u8]]) -> Vec<u8> {
    [&to[..], &from, &kind].into_iter().chain(contents.iter().copied()).flatten().copied().collect()
}
fn checksum(data: &[u8]) -> [u8; 2] {
    let sum: u32 = data.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32).sum();
    let sum = (sum & 0xFFFF) + (sum >> 16);
    (!((sum & 0xFFFF) + (sum >> 16)) as u16).to_be_bytes()
}
fn ip(from: [u8; 4], to: [u8; 4], protocol: u8, contents: &[u8]) -> Vec<u8> {
    let [a, b] = (20 + contents.len() as u16).to_be_bytes();
    let mut p = vec![0x45, 0, a, b, 0, 0, 0, 0, 64, protocol, 0, 0];
    p.extend([from, to].concat());
    let sum = checksum(&p);
    p[10..12].copy_from_slice(&sum);
    p.extend(contents);
    p
}

/// With the small network that QEMU imitates
fn talk(name: &str) {
    let mut card = Card::open(name);
    println!("ok  {name}: address {:02x?}, {} Mbit/s", card.mac, card.speed);
    let gateway = arp(&mut card);
    println!("ok  {name}: ARP");

    // BOOTREQUEST for Ethernet, with the option "discover"
    let mut dhcp = vec![0; 240];
    dhcp[..8].copy_from_slice(&[1, 1, 6, 0, 0xCE, 0x12, 0x9E, 0]);
    dhcp[28..34].copy_from_slice(&card.mac);
    dhcp[236..].copy_from_slice(&[99, 130, 83, 99]);
    dhcp.extend([53, 1, 1, 255]);
    let mut udp = vec![0, 68, 0, 67, 0, 8 + dhcp.len() as u8, 0, 0]; // no checksum
    udp.extend(&dhcp);
    card.send(&frame(BROADCAST, card.mac, [8, 0], &[&ip([0; 4], [255; 4], 17, &udp)])).unwrap();
    let offer = card.expect("DHCP offer", |f| {
        let udp = f.get(34..).filter(|u| f[23] == 17 && u[..4] == [0, 67, 0, 68] && u.len() > 250)?;
        (udp[8] == 2 && udp[12..16] == [0xCE, 0x12, 0x9E, 0] && udp[248..251] == [53, 1, 2]).then(|| udp[24..28].to_vec())
    });
    assert_eq!(offer, ME);
    println!("ok  {name}: DHCP");

    // Pings of every size, at most 32 on their way
    let (mut sent, mut got, mut bytes) = (0u16, 0u16, 0);
    let ping = |n: u16| {
        let size = if n == 0 { 1472 } else { n as usize * 7 % 1473 };
        let mut p = vec![8, 0, 0, 0, 0xCE, 0x12];
        p.extend(n.to_be_bytes());
        p.extend((0..size).map(|i| (i + n as usize) as u8));
        p
    };
    let start = uptime_ms();
    while got < PINGS {
        while sent < PINGS && sent - got < 32 {
            let mut p = ping(sent);
            let sum = checksum(&p);
            p[2..4].copy_from_slice(&sum);
            card.send(&frame(gateway, card.mac, [8, 0], &[&ip(ME, GATEWAY, 1, &p)])).unwrap();
            sent += 1;
        }
        assert!(card.wait(3000), "ping {got} was not answered");
        card.receive_all(|f| {
            if f[12..14] != [8, 0] || f[23] != 1 {
                return;
            }
            let mut expected = ping(got);
            expected[0] = 0; // an answer
            let p = &f[34..][..expected.len()];
            assert!(p[..2] == expected[..2] && p[4..] == expected[4..], "answer {got} is not the next one, or damaged");
            bytes += 2 * f.len() as u64;
            got += 1;
        });
    }
    let ms = (uptime_ms() - start).max(1);
    println!("ok  {name}: {PINGS} pings in order, {} Mbit/s both ways together", bytes * 8 / 1000 / ms);
}

fn arp(card: &mut Card) -> [u8; 6] {
    let request = [&[0, 1, 8, 0, 6, 4, 0, 1][..], &card.mac, &ME, &[0; 6], &GATEWAY].concat();
    card.send(&frame(BROADCAST, card.mac, [8, 6], &[&request])).unwrap();
    let mac = card.mac;
    card.expect("ARP answer", |f| {
        let answers = f[12..14] == [8, 6] && f[20..22] == [0, 2] && f[28..32] == GATEWAY && f[..6] == mac;
        answers.then(|| f[22..28].try_into().unwrap())
    })
}

/// A frame of ours with a number, which `number` finds
fn numbered(to: [u8; 6], from: [u8; 6], n: u32, len: usize) -> Vec<u8> {
    let mut f = frame(to, from, OURS, &[&n.to_be_bytes()]);
    f.extend((f.len()..len).map(|i| (i * 31 + i / 256) as u8));
    f.truncate(len);
    f
}
fn number(f: &[u8]) -> Option<u32> {
    (f[12..14] == OURS).then(|| u32::from_be_bytes(f[14..18].try_into().unwrap()))
}

/// Two cards on one cable. The second is an e1000: for an e1000e, QEMU would keep
/// what does not fit and deliver it later.
fn pair(a: &str, b: &str) {
    let (mut x, mut y) = (Card::open(a), Card::open(b));
    assert!(x.speed == 1000 && y.speed == 1000 && x.mac != y.mac);
    for _ in 0..2 {
        for len in (HEADER..64).chain([65, 128, 1000, 1500, 1512, 1513, MAX_FRAME]) {
            let mut f = numbered(y.mac, x.mac, len as u32, len);
            x.send(&f).unwrap();
            f.resize(len.max(60), 0);
            let got = y.expect("frame", |f| (f[12..14] == OURS).then(|| f.to_vec()));
            assert!(got == f, "{len} bytes: sent {f:02x?}, got {got:02x?}");
        }
        core::mem::swap(&mut x, &mut y);
    }
    println!("ok  {a} {b}: every size");

    for len in [60, MAX_FRAME] {
        let start = uptime_ms();
        let (mut sent, mut got) = (0, [0; 2]);
        let mut frames = [numbered(y.mac, x.mac, 0, len), numbered(x.mac, y.mac, 0, len)];
        while got != [MANY; 2] {
            for _ in 0..50.min(MANY - sent) {
                for (from, f) in [&x, &y].into_iter().zip(&mut frames) {
                    f[14..18].copy_from_slice(&sent.to_be_bytes());
                    from.send(f).unwrap();
                }
                sent += 1;
            }
            for ((to, model), got) in [&mut y, &mut x].into_iter().zip(&frames).zip(&mut got) {
                while *got < sent {
                    assert!(to.wait(3000), "frame {got} is lost");
                    to.receive_all(|f| {
                        let whole = f[..14] == model[..14] && f[18..] == model[18..];
                        assert!(whole && number(f) == Some(*got), "frame {got} is not the next one, or damaged");
                        *got += 1;
                    });
                }
            }
        }
        let (ms, n) = ((uptime_ms() - start).max(1), 2 * MANY as u64);
        println!("ok  {a} {b}: {n} frames of {len} bytes in order, {} frames/s, {} Mbit/s", n * 1000 / ms, n * len as u64 * 8 / 1000 / ms);
    }

    // Nobody fetches what arrives.
    let (before, memory) = (y.counters(), free_kib());
    let mut f = numbered(y.mac, x.mac, 0, 60);
    for n in 0..TOO_MANY {
        f[14..18].copy_from_slice(&n.to_be_bytes());
        x.send(&f).unwrap(); // never blocked by the other side
    }
    assert!(free_kib() + 64 >= memory, "the driver keeps what nobody fetches");
    let mut kept = vec![];
    while y.wait(100) {
        y.receive_all(|f| kept.extend(number(f)));
    }
    let after = y.counters();
    let (received, missed) = (after.received - before.received, after.missed - before.missed);
    assert!(kept.len() >= 255 && kept.is_sorted() && kept[..255].iter().copied().eq(0..255), "{kept:?}");
    assert!(received == kept.len() as u64 && missed > 0 && received + missed == TOO_MANY as u64, "{received} + {missed}");
    x.send(&numbered(y.mac, x.mac, TOO_MANY, 60)).unwrap();
    y.expect("frame after the overflow", |f| (number(f) == Some(TOO_MANY)).then_some(()));
    println!("ok  {a} {b}: overflow, {received} frames of {TOO_MANY} were kept and {missed} counted");

    // A client that ends without a word, and the next one
    drop(y);
    assert_eq!(wait(spawn("/bin/ethernet", &format!("open {b}")).unwrap()).unwrap().1, 0);
    let mut send = |range: core::ops::Range<u32>| {
        for n in range {
            f[14..18].copy_from_slice(&n.to_be_bytes());
            x.send(&f).unwrap();
        }
    };
    send(0..300);
    sleep_ms(50);
    let mut y = Card::open(b);
    assert!(y.counters().missed > after.missed);
    send(1000..1010);
    let first = y.expect("frame for the next client", number);
    assert_eq!(first, 1000, "a frame for an earlier client");
    println!("ok  {a} {b}: clients come and go");
}

/// Requests that make no sense change nothing.
fn garbage(name: &str) {
    let mut card = Card::open(name);
    arp(&mut card);
    for len in [0, 1, HEADER - 1, MAX_FRAME + 1, 2048, 2049, MAX_MESSAGE] {
        assert_eq!(card.send(&vec![0xFF; len]), Err(Errno::Invalid), "{len} bytes");
    }
    let memory = create_memory(4096).unwrap();
    let file = open("/dev/null", O_READ | O_WRITE).unwrap();
    // More often than the driver may have descriptors
    for i in 0..100 {
        for handle in [NO_HANDLE, memory, file, card.pipe] {
            assert_eq!(card.ask(OPEN, handle), Err(Errno::Invalid));
        }
        for op in [0, STATUS + 1, HANG + 1, u32::MAX] {
            assert_eq!(card.ask(op, file), Err(Errno::Invalid));
        }
        card.ask(if i % 2 == 0 { RECEIVE } else { STATUS }, memory).unwrap();
    }
    // No room for the answer
    let mut m = message(STATUS, [0; 3], &mut [], 0);
    assert_eq!(call(card.fd, &mut m, 1000), Err(Errno::TooBig));
    arp(&mut card); // still this client's
    for _ in 0..100 {
        let (reader, writer) = pipe().unwrap();
        card.ask(OPEN, writer).unwrap();
        close(writer).unwrap();
        close(core::mem::replace(&mut card.pipe, reader)).unwrap();
    }
    arp(&mut card);
    close(memory).unwrap();
    close(file).unwrap();
    println!("ok  {name}: garbage");
}

/// The card stops sending: its queue fills up, and the driver resets it.
fn stuck(name: &str) {
    let mut card = Card::open(name);
    let gateway = arp(&mut card);
    let f = frame(gateway, card.mac, OURS, &[]);
    for polite in [true, false] {
        card.drain();
        let before = card.counters();
        card.ask(HANG, NO_HANDLE).unwrap();
        for n in 0..255 {
            assert_eq!(card.send(&f), Ok(()), "{n}");
        }
        assert_eq!(card.send(&f), Err(Errno::Full));
        let start = uptime_ms();
        if polite {
            assert!(card.wait(5000), "nobody said that there is room again");
        }
        while card.send(&f) == Err(Errno::Full) {
            assert!(!polite && uptime_ms() - start < 5000, "no room");
        }
        assert!(uptime_ms() - start > 1000, "too early");
        arp(&mut card);
        assert_eq!(card.counters().unsent - before.unsent, 255);
    }
    println!("ok  {name}: a stuck card");
}

/// The test pulls the cable, and puts it back. Meanwhile, the driver starts again.
fn link(name: &str) {
    let mut card = Card::open(name);
    arp(&mut card);
    for up in [false, true] {
        println!("{name}: ready for link {up}");
        let start = uptime_ms();
        while (card.speed != 0) != up {
            assert!(uptime_ms() - start < 10_000, "no news of the link");
            card.wait(10_000);
            let _ = card.receive().unwrap();
        }
        if !up {
            let before = card.counters().unsent;
            (0..1000).for_each(|_| card.send(&[0xFF; 60]).unwrap());
            assert_eq!(card.counters().unsent - before, 1000);
            kill_driver(number_in(name));
            assert_eq!(read(card.pipe, &mut [0; 256]).and_then(|_| read(card.pipe, &mut [0; 256])), Ok(0));
            card = Card::open(name);
            assert_eq!(card.speed, 0, "after a start without a link");
        }
    }
    arp(&mut card);
    println!("ok  {name}: link down and up");
}

/// Kill the driver again and again while frames come and go.
fn killing(name: &str) {
    const KILLS: u32 = 10;
    let index = number_in(name);
    let mut before = 0;
    for n in 0..KILLS + 3 {
        let mut card = Card::open(name);
        let gateway = arp(&mut card);
        let killer = spawn("/bin/ethernet", &format!("kill-later {index} {}", 20 + n * 37 % 90)).unwrap();
        let mut ping = vec![8, 0, 0, 0, 0, 0, 0, 0];
        ping.extend([0; 1000]);
        ping[2..4].copy_from_slice(&[0xF7, 0xFF]);
        let f = frame(gateway, card.mac, [8, 0], &[&ip(ME, GATEWAY, 1, &ping)]);
        let mut answers = 0;
        let error = loop {
            match card.send(&f).and_then(|_| card.receive().map(Iterator::count)) {
                Ok(n) => answers += n,
                Err(e) => break e,
            }
        };
        assert_eq!(error, Errno::PeerGone);
        assert!(answers > 0 && read(card.pipe, &mut [0; 8192]).is_ok());
        assert_eq!(read(card.pipe, &mut [0; 1]), Ok(0), "the pipe has not ended");
        assert_eq!(wait(killer).unwrap().1, 0);
        drop(card);
        arp(&mut Card::open(name));
        if n == 2 {
            before = free_kib(); // caches are full now
        }
    }
    let after = free_kib();
    assert!(after + 64 >= before, "free memory fell from {before} to {after} KiB");
    println!("ok  {name}: killed {KILLS} times, {before} KiB free before, {after} after");
}
fn number_in(name: &str) -> usize {
    name.trim_start_matches("dev:net").parse().unwrap()
}
/// args: number of the driver, milliseconds
fn kill_later(args: &str) {
    let (index, ms) = args.split_once(' ').unwrap();
    sleep_ms(ms.parse().unwrap());
    kill_driver(index.parse().unwrap());
}
fn kill_driver(index: usize) {
    let devices = read_text("/sys/devices").unwrap();
    let row = devices.lines().filter(|l| l.starts_with("process ethernet ")).nth(index).unwrap();
    kill(row.split(' ').nth(4).unwrap().parse().unwrap()).unwrap();
}
fn free_kib() -> u64 {
    let text = read_text("/sys/memory").unwrap();
    text.split("free ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()
}
