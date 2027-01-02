//! Programs that use the network, started by tests/features/net.py as
//! `net <what>` while the server runs.
use alloc::{format, vec, vec::Vec};
use user::network::*;
use user::sockets::*;
use user::*;

const ME: &str = "/bin/net";
const SOON: u64 = 20_000;
const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
/// What QEMU connects with the test on the other computer
const HOST: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(10, 0, 2, 100), 80);

pub fn main(args: &str) -> i64 {
    let mut words = args.split(' ');
    let what = words.next().unwrap_or("");
    let mut number = || words.next().unwrap().parse::<u64>().unwrap();
    match what {
        "loopback" => loopback(),
        "offline" => offline(),
        "names" => names(),
        "host" => host(number() as usize),
        "again" => again(),
        "echo" => echo(number() as u16),
        "leave" => leave(number() as u16),
        "deaf" => deaf(number() as u16),
        "thief" => thief(number()),
        _ => {
            println!("usage: net. It serves programs that use the network, and init starts it.");
            return 1;
        }
    }
    0
}

fn at(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(HERE, port)
}
fn byte(direction: usize, i: usize) -> u8 {
    (i * 7 + i / 251 * 13 + i / 65521 + direction * 91) as u8
}
fn start(args: &str) -> u64 {
    spawn(ME, args).unwrap()
}
fn end(pid: u64) {
    assert_eq!(wait(pid).unwrap().1, 0);
}
/// For something that another program has to do first
fn soon<R>(mut f: impl FnMut() -> Result<R>) -> R {
    let end = uptime_ms() + SOON;
    loop {
        match f() {
            Ok(r) => return r,
            Err(e) => assert!(uptime_ms() < end, "{e:?}"),
        }
        sleep_ms(5);
    }
}
fn free_kib() -> u64 {
    let text = read_text("/sys/memory").unwrap();
    text.split("free ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()
}
/// The process ids of a program
fn find(name: &str) -> Vec<u64> {
    let devices = read_text("/sys/devices").unwrap();
    let rows = devices.lines().filter(|l| l.strip_prefix("process ").is_some_and(|l| l.split(' ').next() == Some(name)));
    rows.map(|l| l.split(' ').nth(4).unwrap().parse().unwrap()).collect()
}

/// Send and receive at the same time, and check what arrives. `each` gets to know
/// how much has.
fn exchange(s: &TcpStream, send: usize, receive: usize, mine: usize, mut each: impl FnMut(usize)) {
    let (mut sent, mut received) = (0, 0);
    let mut buf = vec![0; MAX_MESSAGE];
    while sent < send || received < receive {
        let mut busy = true;
        if sent < send {
            let n = MAX_MESSAGE.min(send - sent);
            (0..n).for_each(|i| buf[i] = byte(mine, sent + i));
            match s.write(&buf[..n], 0) {
                Ok(n) => (sent, busy) = (sent + n, false),
                Err(e) => assert_eq!(e, Errno::TimedOut),
            }
        }
        if received < receive {
            let most = MAX_MESSAGE.min(receive - received);
            match s.read(&mut buf[..most], 0) {
                Ok(0) => panic!("ended after {received} bytes"),
                Ok(n) => {
                    let wrong = (0..n).find(|&i| buf[i] != byte(1 - mine, received + i));
                    assert_eq!(wrong, None, "after {received} bytes");
                    (received, busy) = (received + n, false);
                    each(received);
                }
                Err(e) => assert_eq!(e, Errno::TimedOut),
            }
        }
        if busy {
            let ready = poll(&mut [PollItem { fd: s.events_fd(), ready: 0 }], SOON).unwrap();
            assert!(ready == 1, "nothing happens after {sent} and {received} bytes");
        }
    }
}
fn speed(bytes: usize, start: u64) -> u64 {
    bytes as u64 * 1000 / 1024 / (uptime_ms() - start).max(1)
}

// --- Without any other computer

fn loopback() {
    let server = start("echo 7");
    let s = soon(|| TcpStream::connect(at(7), SOON));
    let (size, began) = (4 << 20, uptime_ms());
    exchange(&s, size, size, 0, |_| {});
    println!("ok  loopback: {} KiB/s in each direction", speed(size, began));
    s.finish().unwrap();
    assert_eq!(s.read(&mut [0; 9], SOON), Ok(0));
    assert_eq!(s.write(b"more", 0), Err(Errno::PeerGone));
    drop(s);
    end(server);
    assert_eq!(TcpStream::connect(at(7), SOON).err(), Some(Errno::Refused));

    datagrams();
    limits();
    println!("ok  datagrams and limits");
    nonsense();
    println!("ok  nonsense");

    // One that does not read, others that end in the middle
    let deaf = start("deaf 8");
    let quiet = soon(|| TcpStream::connect(at(8), SOON));
    let fill = || core::iter::from_fn(|| quiet.write(&[0; 10_000], 200).ok()).sum::<usize>();
    let taken = fill();
    let mut before = 0;
    for round in 0..25 {
        if round == 5 {
            before = free_kib(); // caches are full now
        }
        // It listens on the same port each time.
        let pid = start("leave 9");
        let s = soon(|| TcpStream::connect(at(9), SOON));
        assert_eq!(s.read(&mut [0; 9], SOON), Ok(5));
        kill(pid).unwrap();
        wait(pid).unwrap();
        let e = soon(|| match s.read(&mut [0; 9], 100) {
            Err(Errno::TimedOut) => Err(Errno::TimedOut),
            other => Ok(other),
        });
        assert!(matches!(e, Ok(0) | Err(Errno::PeerGone)), "{e:?}");
    }
    let after = free_kib();
    assert!(after + 512 >= before, "free memory fell from {before} to {after} KiB");
    // The buffers of both sides, and no more
    let taken = taken + fill();
    assert!((200 << 10..=256 << 10).contains(&taken), "{taken} bytes taken");
    kill(deaf).unwrap();
    wait(deaf).unwrap();
    println!("ok  programs that do not read, or end");
}
/// Send back what comes, for one connection.
fn echo(port: u16) {
    let listener = TcpListener::bind(at(port)).unwrap();
    assert_eq!(listener.address, at(port));
    let (s, from) = listener.accept(SOON).unwrap();
    assert_eq!(*from.ip(), HERE);
    let mut buf = vec![0; MAX_MESSAGE];
    loop {
        let n = s.read(&mut buf, SOON).unwrap();
        // The direction changes, so that a mistake cannot cancel itself out.
        buf[..n].iter_mut().for_each(|b| *b = b.wrapping_add(91));
        match n {
            0 => return,
            n => s.write_all(&buf[..n], SOON).unwrap(),
        }
    }
}
fn leave(port: u16) {
    let listener = soon(|| TcpListener::bind(at(port)));
    let (s, _) = listener.accept(SOON).unwrap();
    let _others: Vec<_> = (0..5).map(|_| TcpStream::start(at(port)).unwrap()).collect();
    s.write_all(b"hello", SOON).unwrap();
    sleep_ms(SOON);
}
fn deaf(port: u16) {
    let listener = TcpListener::bind(at(port)).unwrap();
    let _s = listener.accept(SOON).unwrap();
    sleep_ms(1_000_000);
}

fn datagrams() {
    let (a, b) = (UdpSocket::bind(0).unwrap(), UdpSocket::bind(53).unwrap());
    assert_eq!(UdpSocket::bind(53).err(), Some(Errno::Exists));
    let mut buf = [0; 2000];
    assert_eq!(b.receive_from(&mut buf, 50), Err(Errno::TimedOut));
    for size in [0, 1, 1472] {
        a.send_to(&[7; 2000][..size], at(53)).unwrap();
        assert_eq!(b.receive_from(&mut buf, SOON), Ok((size, at(a.port))));
        assert!(buf[..size].iter().all(|&b| b == 7));
    }
    assert_eq!(a.send_to(&[0; 1473], at(53)), Err(Errno::TooBig));
    b.send_to(b"long answer", at(a.port)).unwrap();
    assert_eq!(a.receive_from(&mut buf[..4], SOON), Ok((4, at(53))));
    assert!(ping(HERE, SOON).unwrap() < 1000);
}
fn limits() {
    // Two rounds, as closing must make room again
    for _ in 0..2 {
        let mut all = vec![];
        let error = loop {
            match UdpSocket::bind(0) {
                Ok(s) => all.push(s),
                Err(e) => break e,
            }
        };
        assert_eq!((error, all.len()), (Errno::Quota, 16));
    }
}

/// A request without the functions of `user::network`
fn raw(server: u64, op: u32, args: [u64; 3], pipe: u64, data: &[u8]) -> Result<[u64; 3]> {
    let mut buf = data.to_vec();
    buf.resize(MAX_MESSAGE, 0);
    let mut m = message(op, args, &mut buf, data.len());
    m.handles[0] = pipe;
    call(server, &mut m, SOON)?;
    if m.op == 0 { Ok(m.args) } else { Err(Errno::from_raw(m.op as i64).unwrap()) }
}
fn nonsense() {
    let server = connect(SERVER).unwrap();
    let (reader, writer) = pipe().unwrap();
    let file = open("/dev/null", O_READ | O_WRITE).unwrap();
    for _ in 0..30 {
        for op in CONNECT..=PING {
            for handle in [NO_HANDLE, reader] {
                assert_eq!(raw(server, op, [u64::MAX; 3], handle, &[]), Err(Errno::Invalid), "{op}");
            }
        }
        for op in [0, PING + 1, SEND - 1, CLOSE + 1, STATUS - 1, STATUS + 1, u32::MAX] {
            assert!(raw(server, op, [u64::MAX; 3], file, &[0xFF; 100]).is_err(), "{op}");
        }
        for op in SEND..=CLOSE {
            assert_eq!(raw(server, op, [u64::MAX; 3], writer, &[]), Err(Errno::NotFound), "{op}");
        }
        assert_eq!(raw(server, ACCEPT, [12345, 0, 0], writer, &[]), Err(Errno::NotFound));
        assert_eq!(raw(server, UDP, [1 << 16, 0, 0], writer, &[]), Err(Errno::Invalid));
        for name in [&b"\xFF\xFE"[..], b"", b"a..b", &[b'a'; 300], &[b'x'; MAX_MESSAGE]] {
            assert!(raw(server, RESOLVE, [0; 3], writer, name).is_err());
        }
    }
    // Things that the kind of socket does not know
    let [udp, ..] = raw(server, UDP, [0; 3], writer, &[]).unwrap();
    let [listener, address, _] = raw(server, LISTEN, [address_to(at(0)), 0, 0], writer, &[]).unwrap();
    for (op, id) in [(ACCEPT, udp), (FINISH, udp), (SEND, listener), (RECEIVE, listener), (FINISH, listener)] {
        let error = raw(server, op, [id, 0, 0], writer, b"x").unwrap_err();
        assert!(matches!(error, Errno::Invalid | Errno::Unreachable), "{op}: {error:?}");
    }
    assert_eq!(raw(server, ACCEPT, [listener, 0, 0], writer, &[]), Err(Errno::Busy));
    end(start(&format!("thief {listener}")));
    // It is still there.
    drop(TcpStream::connect(address_from(address), SOON).unwrap());
    for id in [udp, listener] {
        raw(server, CLOSE, [id, 0, 0], NO_HANDLE, &[]).unwrap();
        assert_eq!(raw(server, CLOSE, [id, 0, 0], NO_HANDLE, &[]), Err(Errno::NotFound));
    }
    [server, reader, writer, file].into_iter().for_each(|fd| close(fd).unwrap());
}
/// Uses a socket of another program.
fn thief(id: u64) {
    let server = connect(SERVER).unwrap();
    let (_reader, writer) = pipe().unwrap();
    for op in [ACCEPT, SEND, RECEIVE, FINISH, CLOSE] {
        assert_eq!(raw(server, op, [id, 0, 0], writer, &[]), Err(Errno::NotFound), "{op}");
    }
}

/// On a computer without a network card
fn offline() {
    let s = soon(status);
    assert_eq!((s.mac, s.speed, s.address), ([0; 6], 0, Ipv4Addr::UNSPECIFIED));
    assert_eq!(resolve("example.com", SOON), Err(Errno::Unreachable));
    assert_eq!(TcpStream::connect(HOST, SOON).err(), Some(Errno::Unreachable));
    assert_eq!(UdpSocket::bind(0).unwrap().send_to(b"x", HOST), Err(Errno::Unreachable));
    println!("ok  offline");
}
/// The server ends, and `init` starts another one.
fn again() {
    let s = soon(|| TcpListener::bind(at(0)));
    let old = soon(|| running().ok_or(Errno::NotFound));
    kill(old).unwrap();
    assert_eq!(s.accept(SOON).err(), Some(Errno::PeerGone));
    drop(s);
    let new = soon(|| running().filter(|&pid| pid != old).ok_or(Errno::NotFound));
    soon(|| TcpListener::bind(at(0)));
    println!("ok  the server was started again, {old} {new}");
}
/// The server, whose parent is `init`, unlike that of this program
fn running() -> Option<u64> {
    let list = read_text("/sys/tasks").unwrap();
    let rows: Vec<Vec<_>> = list.lines().map(|l| l.split_whitespace().collect()).collect();
    let init = rows.iter().find(|r| r.last() == Some(&"init"))?[0];
    rows.iter().find(|r| r[1] == init && r.last() == Some(&"net")).map(|r| r[0].parse().unwrap())
}

// --- With the test on the other side of the cable

fn names() {
    let s = soon(|| status().and_then(|s| if s.address.is_unspecified() { Err(Errno::Busy) } else { Ok(s) }));
    println!("ok  address {} mask {} gateway {} dns {} speed {}", s.address, s.mask, s.gateway, s.dns[0], s.speed);
    for name in ["cerne.test", "CERNE.test", "missing.test", "silent.test", "10.1.2.3"] {
        println!("ok  {name}: {:?}", resolve(name, SOON));
    }
    ping(s.gateway, SOON).unwrap();
    println!("ok  ping");
}

fn host(mib: usize) {
    let s = soon(|| TcpStream::connect(HOST, SOON));
    let size = mib << 20;
    for (down, up, kills) in [(size, 0, 0), (0, size, 0), (size, size, 4)] {
        let (began, mut killed) = (uptime_ms(), 0);
        s.write_all(&[(down as u64).to_le_bytes(), (up as u64).to_le_bytes()].concat(), SOON).unwrap();
        exchange(&s, up, down, 0, |received| {
            if killed < kills && received > down / (kills + 1) * (killed + 1) {
                find("ethernet").into_iter().for_each(|pid| kill(pid).unwrap());
                killed += 1;
            }
        });
        let mut verdict = [0];
        assert_eq!(s.read(&mut verdict, SOON), Ok(1));
        assert_eq!(verdict, *b"y", "damaged on the way up");
        assert_eq!(killed, kills);
        println!("ok  {down} bytes down, {up} up, driver killed {kills} times: {} KiB/s", speed(down + up, began));
    }
}
