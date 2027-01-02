//! Checks the kernel's promises from the outside, as an ordinary program.
//! With an argument, it plays one of the badly behaved children instead.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format, string::String, vec::Vec};
use core::arch::asm;
use core::hint::black_box;
use user::ui::Event;
use user::*;

entry!(main);

const ME: &str = "/bin/selftest";
const KERNEL_ADDRESS: u64 = 0xFFFF_FFFF_8010_0000;

fn main(args: &str) -> i64 {
    if !args.is_empty() {
        return child(args);
    }
    let tests: [(&str, fn()); 17] = [
        ("bad pointers are refused", bad_pointers),
        ("bad programs are refused", bad_programs),
        ("misbehaving programs die alone", isolation),
        ("busy programs are preempted", preemption),
        ("cpu shares follow weights", shares),
        ("sse registers survive switches", registers),
        ("quotas hold", quotas),
        ("programs exchange messages", messages),
        ("programs can be killed", killing),
        ("pipes and polling", pipes),
        ("memory can be shared", sharing),
        ("files in memory", || files("/tmp")),
        ("files on disk", || files("/disk")),
        ("files move and have properties", moving),
        ("disk writes survive driver failures", driver_failures),
        ("a full disk recovers", full_disk),
        ("nothing leaks", leaks),
    ];
    for (name, test) in tests {
        let start = uptime_ms();
        test(); // a failure panics, which exits with a nonzero code
        println!("ok  {name} ({} ms)", uptime_ms() - start);
    }
    println!("boot count on this disk: {}", count_boots());
    println!("ALL TESTS PASSED");
    0
}

fn child(args: &str) -> i64 {
    let (what, n) = args.split_once(' ').unwrap_or((args, "0"));
    let n: u64 = n.parse().unwrap_or(0);
    unsafe {
        match what {
            "exit" => return n as i64,
            "read-kernel" => return black_box(*(KERNEL_ADDRESS as *const u8)) as i64,
            "read-direct-map" => return black_box(*(0xFFFF_8000_0010_0000 as *const u8)) as i64,
            "null" => asm!("mov byte ptr [{}], 1", in(reg) 0u64),
            "write-code" => (main as *const () as *mut u8).write_volatile(0),
            "run-stack" => {
                let code = [0xC3u8; 16];
                asm!("call {}", in(reg) code.as_ptr(), clobber_abi("C"));
            }
            "cli" => asm!("cli"),
            "port" => asm!("out 0x64, al", in("al") 0xFEu8), // would reset the PC
            "divide" => asm!("div {}", in(reg) 0u64, inout("rax") 1u64 => _, inout("rdx") 0u64 => _),
            "bad-opcode" => asm!("ud2"),
            "bad-stack" => asm!("mov rsp, 0x1234", "push rax", "ud2", options(noreturn)),
            "overflow" => return overflow(0) as i64,
            "spin" => return spin_until(n),
            "spin-low" => {
                lower_weight(DEFAULT_WEIGHT / 4).unwrap();
                return spin_until(n);
            }
            "loop" => loop {
                core::hint::spin_loop();
            },
            "sleep" => sleep_ms(1_000_000),
            "echo-server" => return echo_server(n),
            "mute-server" => {
                let fd = listen("mute").unwrap();
                let mut buf = [0; 16];
                receive(fd, &mut user::message(0, [0; 3], &mut buf, 0), FOREVER).unwrap();
                return 0; // without answering
            }
            "wait-forever" => {
                let fd = listen("idle").unwrap();
                let mut buf = [0; 16];
                let _ = receive(fd, &mut user::message(0, [0; 3], &mut buf, 0), FOREVER);
            }
            "client" => {
                let fd = connect("echo").unwrap();
                for i in 0..200u64 {
                    let mut buf = (n * 1000 + i).to_le_bytes();
                    let mut m = user::message(1, [n, i, 0], &mut buf, 8);
                    call(fd, &mut m, FOREVER).unwrap();
                    if m.args != [n + 1, i + 1, 0] || u64::from_be_bytes(buf) != n * 1000 + i {
                        return 1;
                    }
                }
                return 0;
            }
            "pipe-end" => {
                write_all(1, &[b'x'; 20_000]).unwrap(); // more than a pipe holds
                return 0;
            }
            "painter" => {
                let fd = listen("painter").unwrap();
                let mut buf = [0; 8];
                let mut m = user::message(0, [0; 3], &mut buf, 0);
                m.accept = 1;
                let token = receive(fd, &mut m, FOREVER).unwrap();
                let p = map_memory(m.handles[0], n * 4096).unwrap();
                for i in 0..n as usize {
                    assert_eq!(p.add(i * 4096).read_volatile(), 7);
                    p.add(i * 4096).write_volatile(i as u8);
                }
                m.op = 0;
                m.args = [m.sender, 0, 0];
                m.handles = [NO_HANDLE; 2];
                reply(fd, token, &m).unwrap();
                return 0;
            }
            // End while owning a bit of everything
            "leaver" => {
                let memory = create_memory(1 << 20).unwrap();
                map_memory(memory, 1).unwrap();
                map_memory(memory, 1).unwrap();
                pipe().unwrap();
                listen("leaver").unwrap();
                connect("leaver").unwrap();
                return 0;
            }
            "brief-window" => {
                let w = user::ui::Window::open("Brief", 300, 200).unwrap();
                w.present();
                return 0; // without closing it
            }
            "rude-window" => return rude_window(),
            "window" => return obedient_window(&args["window ".len()..]),
            "frame" => return resizable_window(&args["frame ".len()..]),
            "menus" => return windows_with_menus(&args["menus ".len()..]),
            "install" => return install_copies(n),
            "sse" => return sse(n),
            "disk-stress" => return disk_stress(),
            "disk-writer" => return disk_writer(),
            "install-disk" | "prepare-disk" => {
                let name = args[what.len()..].trim_start();
                println!("{:?}", if what == "install-disk" { install_disk(name) } else { prepare_disk(name) });
                return 0;
            }
            "turn-off" => return if user::power(Power::Off) == Err(Errno::Denied) { 7 } else { 0 },
            "checksum" => return checksum(&args["checksum ".len()..]),
            "power" => return power(n),
            "write-pattern" => {
                let fd = open("/disk/pattern", O_WRITE | O_CREATE | O_TRUNC).unwrap();
                let mut buf = [0; 32 << 10];
                for at in (0..n as usize).step_by(buf.len()) {
                    (0..buf.len()).for_each(|i| buf[i] = pattern(at + i));
                    write_all(fd, &buf[..(n as usize - at).min(32 << 10)]).unwrap();
                }
                return 0;
            }
            // The first n bytes are the pattern; whatever follows is not looked at.
            "check-pattern" => {
                let fd = open("/disk/pattern", O_READ).unwrap();
                let (mut buf, mut at) = ([0; 4096], 0);
                while at < n as usize {
                    let got = read(fd, &mut buf).unwrap().min(n as usize - at);
                    assert!(got > 0 && (0..got).all(|i| buf[i] == pattern(at + i)), "damaged near byte {at}");
                    at += got;
                }
                return 0;
            }
            "orphan-maker" => {
                spawn(ME, "exit 0").unwrap();
                return 0;
            }
            _ => return 99,
        }
    }
    0 // reached only if the kernel failed to stop us
}

#[inline(never)]
#[allow(unconditional_recursion)]
fn overflow(depth: u64) -> u64 {
    let frame = black_box([depth; 64]);
    overflow(depth + 1) + frame[7]
}
fn spin_until(end: u64) -> i64 {
    let mut rounds = 0;
    while uptime_ms() < end {
        for i in 0..20_000 {
            black_box(i);
        }
        rounds += 1;
    }
    rounds
}
/// Keep a value unique to this process in xmm registers while others run.
fn sse(n: u64) -> i64 {
    let value = n * 0x1111_1111_1111;
    for i in 0..2000u64 {
        let (a, b): (u64, u64);
        unsafe {
            asm!("movq xmm3, {v}", "movq xmm15, {v}", "mov ecx, 3000", "2: dec ecx", "jnz 2b",
                 "mov eax, 7", "int 0x80", "movq {a}, xmm3", "movq {b}, xmm15",
                 v = in(reg) value + i, a = out(reg) a, b = out(reg) b,
                 out("rcx") _, out("rax") _, out("xmm3") _, out("xmm15") _);
        }
        if a != value + i || b != value + i {
            return 1;
        }
    }
    0
}

fn run(args: &str) -> i64 {
    let pid = spawn(ME, args).unwrap();
    wait(pid).unwrap().1
}
/// "word number", without a heap
fn with_number<R>(word: &str, n: u64, f: impl FnOnce(&str) -> R) -> R {
    struct Buf([u8; 64], usize);
    impl core::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            self.0[self.1..self.1 + s.len()].copy_from_slice(s.as_bytes());
            self.1 += s.len();
            Ok(())
        }
    }
    let mut b = Buf([0; 64], 0);
    core::fmt::Write::write_fmt(&mut b, format_args!("{word} {n}")).unwrap();
    f(core::str::from_utf8(&b.0[..b.1]).unwrap())
}

fn bad_pointers() {
    let fd = open("/tmp/ptr", O_READ | O_WRITE | O_CREATE).unwrap();
    write_all(fd, b"some data").unwrap();
    for address in [0, KERNEL_ADDRESS, 0xFFFF_8000_0010_0000, 0x5000_0000_0000, 0x8000_0000_0000, u64::MAX - 3] {
        seek(fd, 0).unwrap();
        assert_eq!(syscall(Sys::Write, [fd, address, 8, 0]), Err(Errno::Fault), "write from {address:#x}");
        assert_eq!(syscall(Sys::Read, [fd, address, 8, 0]), Err(Errno::Fault), "read to {address:#x}");
        assert_eq!(syscall(Sys::Open, [address, 8, O_READ, 0]), Err(Errno::Fault));
        assert_eq!(syscall(Sys::Spawn, [ME.as_ptr() as u64, ME.len() as u64, address, 8]), Err(Errno::Fault));
        assert_eq!(syscall(Sys::Wait, [0, address, 0, 0]), Err(Errno::Fault));
        let (tmp, len) = ("/tmp/ptr".as_ptr() as u64, 8);
        for call in [Sys::FileInfo, Sys::DiskInfo] {
            assert_eq!(syscall(call, [address, len, &raw const fd as u64, 0]), Err(Errno::Fault));
            assert_eq!(syscall(call, [tmp, len, address, 0]), Err(Errno::Fault));
        }
        assert_eq!(syscall(Sys::InstallDisk, [address, len, 0, 0]), Err(Errno::Fault));
        assert_eq!(syscall(Sys::Rename, [address, len, tmp, len]), Err(Errno::Fault));
        assert_eq!(syscall(Sys::Rename, [tmp, len, address, len]), Err(Errno::Fault));
        assert_eq!(syscall(Sys::Rename, [tmp, len, tmp, u64::MAX]), Err(Errno::TooBig));
    }
    // The kernel must not write to our read-only pages on our behalf either.
    seek(fd, 0).unwrap();
    assert_eq!(syscall(Sys::Read, [fd, main as *const () as u64, 8, 0]), Err(Errno::Fault));
    assert_eq!(syscall(Sys::Read, [99, 0, 0, 0]), Err(Errno::BadFd));
    let unknown: i64;
    unsafe { asm!("int 0x80", inout("rax") 12345i64 => unknown) };
    assert_eq!(unknown, -(Errno::NoSuchCall as i64));
    close(fd).unwrap();
    unlink("/tmp/ptr").unwrap();
}

fn bad_programs() {
    // Not with files on it, nor with a /disk in place
    assert_eq!(prepare_disk("disk0"), Err(Errno::Exists));
    assert_eq!(prepare_disk("console"), Err(Errno::NotFound));
    // Only when started from the installation medium; see tests/features/install_disk.py
    for name in ["disk0", "console", "none", "", "disk0\0"] {
        assert_eq!(install_disk(name), Err(Errno::Denied));
    }
    let long = [0xFFu8; PATH_MAX + 1]; // and not text
    for (len, error) in [(PATH_MAX + 1, Errno::TooBig), (PATH_MAX, Errno::Invalid), (usize::MAX, Errno::TooBig)] {
        assert_eq!(syscall(Sys::InstallDisk, [long.as_ptr() as u64, len as u64, 0, 0]), Err(error));
    }
    for how in [0, 3, 1 << 32 | 1, u64::MAX] {
        assert_eq!(syscall(Sys::Power, [how, 0, 0, 0]), Err(Errno::Invalid));
    }
    // Only programs of the system may do it; tests/features/power.py does.
    write_file("/tmp/other", &read_file(ME, 4 << 20).unwrap()).unwrap();
    let other = spawn("/tmp/other", "turn-off").unwrap();
    assert_eq!(wait(other), Ok((other, 7)), "a program that is not the system's may turn the computer off");
    unlink("/tmp/other").unwrap();
    assert_eq!(spawn("/bin/none", ""), Err(Errno::NotFound));
    assert_eq!(spawn("/bin", ""), Err(Errno::IsDir));
    // Damage a real program's headers in many ways: loading may fail or the
    // program may crash, but the kernel must survive.
    let mut header = [0; 512];
    let source = open(ME, O_READ).unwrap();
    read(source, &mut header).unwrap();
    close(source).unwrap();
    let mut seed = 12345u32;
    let mut refused = 0;
    for _ in 0..300 {
        let fd = open("/tmp/bad", O_WRITE | O_CREATE | O_TRUNC).unwrap();
        let mut h = header;
        for _ in 0..3 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            h[(seed >> 8) as usize % 260] = (seed >> 20) as u8;
        }
        write_all(fd, &h).unwrap();
        close(fd).unwrap();
        match spawn("/tmp/bad", "exit 0") {
            Ok(pid) => {
                wait(pid).unwrap();
            }
            Err(_) => refused += 1,
        }
    }
    assert!(refused > 200, "only {refused} of 300 damaged programs refused");
    unlink("/tmp/bad").unwrap();
}

fn isolation() {
    const PAGE_FAULT: i64 = KILLED + 14;
    const PROTECTION: i64 = KILLED + 13;
    for (what, code) in [
        ("read-kernel", PAGE_FAULT), ("read-direct-map", PAGE_FAULT), ("null", PAGE_FAULT),
        ("write-code", PAGE_FAULT), ("run-stack", PAGE_FAULT), ("cli", PROTECTION), ("port", PROTECTION),
        ("divide", KILLED), ("bad-opcode", KILLED + 6), ("bad-stack", PAGE_FAULT), ("overflow", PAGE_FAULT),
    ] {
        assert_eq!(run(what), code, "{what}");
    }
    assert_eq!(with_number("exit", 42, run), 42);
}

fn preemption() {
    usually("a 20 ms sleep takes less than 100 ms", || longest_sleep() < 100);
}
/// For what depends on time. The emulator can be stopped itself for a while, so
/// one good result in five counts; our own mistakes come back every time.
fn usually(what: &str, test: impl Fn() -> bool) {
    assert!((0..5).any(|_| test()), "five times not: {what}");
}
/// While others use the whole CPU, and make a system call only now and then
fn longest_sleep() -> u64 {
    let end = uptime_ms() + 700;
    let pids = [0; 3].map(|_| with_number("spin", end, |a| spawn(ME, a)).unwrap());
    let mut worst = 0;
    for _ in 0..20 {
        let before = uptime_ms();
        sleep_ms(20);
        worst = worst.max(uptime_ms() - before);
    }
    for p in pids {
        assert!(wait(p).unwrap().1 > 0, "a program never ran");
    }
    worst
}

fn shares() {
    usually("the normal program gets about 4 times as much as the low one", || {
        let end = uptime_ms() + 1500;
        let normal = with_number("spin", end, |a| spawn(ME, a)).unwrap();
        let low = with_number("spin-low", end, |a| spawn(ME, a)).unwrap();
        let (n, l) = (wait(normal).unwrap().1, wait(low).unwrap().1);
        println!("    weight 64 : 16 gave work {n} : {l}");
        n > 3 * l && n < 5 * l
    });
    assert_eq!(lower_weight(DEFAULT_WEIGHT * 2), Err(Errno::Denied));
}

fn registers() {
    let pids = [1, 2, 3].map(|n| with_number("sse", n, |a| spawn(ME, a)).unwrap());
    for p in pids {
        assert_eq!(wait(p).unwrap().1, 0, "registers were mixed up");
    }
}

fn quotas() {
    // Files: 0, 1, 2 are taken.
    let mut fds = [0; 61];
    for fd in &mut fds {
        *fd = open("/dev/null", O_READ).unwrap();
    }
    assert_eq!(open("/dev/null", O_READ), Err(Errno::Quota));
    fds.iter().for_each(|&fd| close(fd).unwrap());
    // Memory
    assert_eq!(grow_heap(1 << 30).err(), Some(Errno::Quota));
    let p = grow_heap(1 << 20).unwrap();
    for i in (0..1 << 20).step_by(4096) {
        unsafe {
            assert_eq!(p.add(i).read_volatile(), 0, "fresh memory is not zeroed");
            p.add(i).write_volatile(1);
        }
    }
    // Children
    let mut n = 0;
    while spawn(ME, "exit 0").is_ok() {
        n += 1;
        assert!(n <= 32, "no limit on children");
    }
    for _ in 0..n {
        wait(0).unwrap();
    }
    assert_eq!(wait(0), Err(Errno::NoChild));
    assert_eq!(n, 32);
    // Memory files
    let fd = open("/tmp/big", O_WRITE | O_CREATE).unwrap();
    let block = [7; 4096];
    let mut size = 0;
    while let Ok(k) = write(fd, &block) {
        size += k;
        assert!(size <= 8 << 20, "no limit on file size");
    }
    close(fd).unwrap();
    unlink("/tmp/big").unwrap();
}

/// Answers `requests` times with reversed data and incremented arguments.
fn echo_server(requests: u64) -> i64 {
    let fd = listen("echo").unwrap();
    let mut buf = [0; 10_000];
    for _ in 0..requests {
        let mut m = user::message(0, [0; 3], &mut buf, 0);
        let token = receive(fd, &mut m, FOREVER).unwrap();
        assert_eq!(reply(fd, token + 1000, &m), Err(Errno::NotFound)); // no such request
        buf[..m.len as usize].reverse();
        (m.op, m.args) = (0, [m.args[0] + 1, m.args[1] + 1, 0]);
        reply(fd, token, &m).unwrap();
        assert_eq!(reply(fd, token, &m), Err(Errno::NotFound)); // already answered
    }
    0
}
fn connect_soon(name: &str) -> u64 {
    for _ in 0..100 {
        match connect(name) {
            Err(Errno::NotFound) => sleep_ms(5),
            other => return other.unwrap(),
        }
    }
    panic!("server {name} did not appear");
}

/// How several network frames travel in one message
fn frames() {
    let mut answer = [0; 20];
    let used = net::add_frame(&mut answer, 0, b"first").unwrap();
    let used = net::add_frame(&mut answer, used, b"").unwrap();
    let used = net::add_frame(&mut answer, used, b"the third").unwrap();
    assert_eq!((used, net::add_frame(&mut answer, used, b"")), (20, None));
    assert!(net::frames(&answer).eq([&b"first"[..], b"", b"the third"]));
    assert_eq!(net::frames(&answer[..19]).count(), 2); // cut off
    let mac = [2, 0, 0, 1, 2, 0xFF];
    assert_eq!(net::mac_from(net::mac_to(mac)), mac);
}

fn messages() {
    frames();
    assert_eq!(connect("echo"), Err(Errno::NotFound));
    // One large message, then three clients at once.
    let server = spawn(ME, "echo-server 601").unwrap();
    let fd = connect_soon("echo");
    let mut buf = [0; 10_000];
    (0..buf.len()).for_each(|i| buf[i] = pattern(i));
    let mut m = user::message(5, [1, 2, 3], &mut buf, 10_000);
    call(fd, &mut m, 1000).unwrap();
    assert_eq!((m.op, m.args, m.len), (0, [2, 3, 0], 10_000));
    assert!((0..buf.len()).all(|i| buf[i] == pattern(9_999 - i)), "data was damaged");
    let clients = [1, 2, 3].map(|n| with_number("client", n, |a| spawn(ME, a)).unwrap());
    clients.iter().for_each(|&c| assert_eq!(wait(c).unwrap().1, 0));
    assert_eq!(wait(server).unwrap().1, 0);
    let mut m = user::message(5, [0; 3], &mut buf, 0);
    assert_eq!(call(fd, &mut m, 1000), Err(Errno::PeerGone));
    close(fd).unwrap();

    // A server that dies while we wait
    let server = spawn(ME, "mute-server").unwrap();
    let fd = connect_soon("mute");
    assert_eq!(call(fd, &mut m, FOREVER), Err(Errno::PeerGone));
    close(fd).unwrap();
    wait(server).unwrap();

    // Our own server, which never answers, and bad uses
    let server = listen("self").unwrap();
    assert_eq!(listen("self"), Err(Errno::Busy));
    let client = connect("self").unwrap();
    let start = uptime_ms();
    assert_eq!(call(client, &mut m, 50), Err(Errno::TimedOut));
    assert!((50..150).contains(&(uptime_ms() - start)));
    assert_eq!(receive(server, &mut m, 0), Err(Errno::TimedOut)); // the request is gone
    assert_eq!(receive(client, &mut m, 0), Err(Errno::BadFd));
    assert_eq!(call(server, &mut m, 0), Err(Errno::BadFd));
    assert_eq!(wait_interrupt(server, 0), Err(Errno::Denied));
    // Only drivers speak for devices, and may tell them where memory is. A
    // server in the same place as a driver's is not enough.
    assert_eq!(listen("dev:net0"), Err(Errno::Denied));
    assert_eq!(listen("dev:"), Err(Errno::Denied));
    assert_eq!(server, DRIVER_FD);
    let memory = create_memory(4096).unwrap();
    for (fd, page) in [(memory, 0), (memory, 1), (client, 0), (99, 0), (u64::MAX, u64::MAX)] {
        assert_eq!(dma_address(fd, page), Err(Errno::Denied));
    }
    close(memory).unwrap();
    m.data = KERNEL_ADDRESS;
    m.len = 8;
    assert_eq!(call(client, &mut m, 50), Err(Errno::Fault));
    m.len = MAX_MESSAGE as u64 + 1;
    assert_eq!(call(client, &mut m, 50), Err(Errno::TooBig));
    assert_eq!(syscall(Sys::Call, [client, KERNEL_ADDRESS, 50, 0]), Err(Errno::Fault));
    close(server).unwrap();
    close(client).unwrap();
}

fn pipes() {
    let (reader, writer) = pipe().unwrap();
    let mut item = [PollItem { fd: reader, ready: 9 }];
    assert_eq!(poll(&mut item, 0), Ok(0));
    assert_eq!(item[0].ready, 0);
    write_all(writer, b"hello").unwrap();
    assert_eq!(poll(&mut item, FOREVER), Ok(1));
    let mut buf = [0; 64];
    assert_eq!(read(reader, &mut buf), Ok(5));
    assert_eq!(write(reader, b"x"), Err(Errno::Denied));
    // Fill it up: nothing is written in part.
    let mut chunks = 0;
    while try_write(writer, &[1; 1000]).is_ok() {
        chunks += 1;
    }
    assert_eq!((chunks, try_write(writer, &[1; 1000])), (8, Err(Errno::Full)));
    close(reader).unwrap();
    assert_eq!(write(writer, b"x"), Err(Errno::PeerGone));
    assert_eq!(poll(&mut [PollItem { fd: writer, ready: 0 }], 0), Ok(1));
    close(writer).unwrap();

    // A child's output, more than the pipe can hold, until the end of file
    let (reader, writer) = pipe().unwrap();
    duplicate(1, 9).unwrap();
    duplicate(writer, 1).unwrap();
    let child = spawn(ME, "pipe-end");
    duplicate(9, 1).unwrap();
    close(9).unwrap();
    close(writer).unwrap();
    let mut total = 0;
    loop {
        let start = uptime_ms();
        poll(&mut [PollItem { fd: reader, ready: 0 }, PollItem { fd: 0, ready: 0 }], 2000).unwrap();
        assert!(uptime_ms() - start < 1000, "poll missed the data");
        match read(reader, &mut buf).unwrap() {
            0 => break,
            n => total += n,
        }
    }
    assert_eq!(total, 20_000);
    close(reader).unwrap();
    wait(child.unwrap()).unwrap();
    let start = uptime_ms();
    assert_eq!(poll(&mut [], 50), Ok(0));
    assert!((50..150).contains(&(uptime_ms() - start)));
    assert_eq!(poll(&mut [PollItem { fd: 50, ready: 0 }], 0), Err(Errno::BadFd));
    assert_eq!(syscall(Sys::Poll, [KERNEL_ADDRESS, 1, 0, 0]), Err(Errno::Fault));
}

fn sharing() {
    const PAGES: usize = 300;
    let memory = create_memory(PAGES as u64 * 4096).unwrap();
    assert_eq!(map_memory(memory, PAGES as u64 * 4096 + 1), Err(Errno::Invalid));
    let p = map_memory(memory, PAGES as u64 * 4096).unwrap();
    for i in 0..PAGES {
        unsafe {
            assert_eq!(p.add(i * 4096).read_volatile(), 0, "shared memory is not zeroed");
            p.add(i * 4096).write_volatile(7);
        }
    }
    let child = with_number("painter", PAGES as u64, |a| spawn(ME, a)).unwrap();
    let fd = connect_soon("painter");
    let mut buf = [0; 8];
    let mut m = user::message(1, [0; 3], &mut buf, 0);
    m.handles = [memory, NO_HANDLE];
    call(fd, &mut m, FOREVER).unwrap();
    assert_eq!(m.args[0], pid(), "wrong sender");
    close(memory).unwrap(); // the mapping stays
    wait(child).unwrap();
    assert!((0..PAGES).all(|i| unsafe { p.add(i * 4096).read_volatile() } == i as u8));
    // Servers and clients must not travel.
    m.handles = [fd, NO_HANDLE];
    assert_eq!(call(fd, &mut m, 0), Err(Errno::Denied));
    close(fd).unwrap();

    unsafe {
        assert_eq!(unmap_memory(p.add(4096)), Err(Errno::Invalid));
        unmap_memory(p).unwrap();
        assert_eq!(unmap_memory(p), Err(Errno::Invalid));
    }
    assert_eq!(syscall(Sys::Open, [p as u64, 8, O_READ, 0]), Err(Errno::Fault)); // really gone
    assert_eq!(create_memory(MAX_SHARED + 1), Err(Errno::TooBig));
    assert_eq!(create_memory(0), Err(Errno::Invalid));
    assert_eq!(dma_address(0, 0), Err(Errno::Denied));
    // Mapping counts toward the quota.
    let memory = create_memory(4 << 20).unwrap();
    let mut maps = [core::ptr::null_mut(); 10];
    let mut n = 0;
    while let Ok(p) = map_memory(memory, 0) {
        maps[n] = p;
        n += 1;
    }
    assert_eq!((n, map_memory(memory, 0).err()), (7, Some(Errno::Quota)));
    maps[..n].iter().for_each(|&p| unsafe { unmap_memory(p).unwrap() });
    close(memory).unwrap();
}

/// Run by tests/desktop.py: treats the desktop badly, then reports success in a
/// file. If the desktop falls for anything, that file never appears.
fn rude_window() -> i64 {
    let fd = connect(gui::SERVER).unwrap();
    let mut data = [b'?'; MAX_MESSAGE];
    let (events, writer) = pipe().unwrap();
    let small = create_memory(4096).unwrap();
    let file = open("/tmp/not-a-pipe", O_WRITE | O_CREATE).unwrap();
    let huge = gui::MAX_WIDTH + 1;
    for (args, handles) in [
        ([0, 10, 0], [small, writer]),
        ([huge, 10, 0], [small, writer]),
        ([u64::MAX, u64::MAX, 0], [small, writer]),
        ([100, 100, 0], [small, writer]), // more pixels than memory
        ([10, 10, 0], [small, NO_HANDLE]),
        ([10, 10, 0], [NO_HANDLE, writer]),
        ([10, 10, 0], [writer, small]),
        ([10, 10, 0], [small, file]),
        ([10, 10, u64::MAX], [small, writer]), // unknown options
        ([10, 10, 8], [small, writer]),
        ([10, 10, 1 << 48], [small, writer]),
        ([10, 10, gui::RESIZABLE | gui::min_size(11, 1)], [small, writer]), // smaller than it may be
    ] {
        let mut m = user::message(gui::OPEN, args, &mut data, 5);
        m.handles = handles;
        call(fd, &mut m, 2000).unwrap();
        assert_ne!(m.op, 0, "{args:?} {handles:?} was accepted");
    }
    // Other programs' windows are off limits.
    for id in 0..20 {
        for op in (1..=gui::NEXT_HOVER).filter(|&op| op != gui::NOTIFY).chain([99]) {
            let mut m = user::message(op, [id, 0, 0], &mut data, 5);
            call(fd, &mut m, 2000).unwrap();
            assert_ne!(m.op, 0, "window {id} obeyed a stranger");
        }
    }
    let mut m = user::message(gui::TITLE, [1, 0, 0], &mut data, MAX_MESSAGE);
    call(fd, &mut m, 2000).unwrap();
    assert_eq!(m.op, Errno::TooBig as u32);
    // Its own window has the keyboard, but this is not text.
    let mut m = user::message(gui::OPEN, [10, 10, 0], &mut data, 5);
    m.handles = [small, writer];
    call(fd, &mut m, 2000).unwrap();
    assert_eq!(m.op, 0);
    let id = m.args[0];
    let invalid = Errno::Invalid as u32;
    for (op, answer) in [(gui::COPY, invalid), (gui::RESIZE, invalid), (gui::CLOSE, 0), (gui::PASTE, Errno::NotFound as u32)] {
        let mut m = user::message(op, [id, 0, 0], &mut [0xFF; MAX_MESSAGE], MAX_MESSAGE);
        call(fd, &mut m, 2000).unwrap();
        assert_eq!(m.op, answer);
    }
    // One that can change its size. More tries than the desktop can have files open
    let mut m = user::message(gui::OPEN, [32, 32, gui::RESIZABLE | gui::NO_TITLE_BAR], &mut data, 5);
    m.handles = [small, writer];
    call(fd, &mut m, 2000).unwrap();
    assert_eq!(m.op, 0);
    let id = m.args[0];
    for _ in 0..20 {
        for (op, a, b, handle, good) in [
            (gui::RESIZE, 0, 10, small, false),
            (gui::RESIZE, 10, huge, small, false),
            (gui::RESIZE, u64::MAX, u64::MAX, small, false),
            (gui::RESIZE, 32, 33, small, false), // more pixels than memory
            (gui::RESIZE, 10, 10, NO_HANDLE, false),
            (gui::RESIZE, 10, 10, writer, false),
            (gui::RESIZE, 1, 1, small, true), // not what it was asked for
            (gui::RESIZE, 1024, 1, small, true),
            (gui::POINTER, gui::shape::RESIZE_UP, 0, NO_HANDLE, true),
            (gui::POINTER, gui::shape::RESIZE_UP + 1, 0, small, false),
            (gui::POINTER, u64::MAX, 0, NO_HANDLE, false),
        ] {
            let mut m = user::message(op, [id, a, b], &mut data, 0);
            m.handles[0] = handle;
            call(fd, &mut m, 2000).unwrap();
            assert_eq!(m.op == 0, good, "{op} {a} {b} {handle}");
        }
    }
    let long = [b"F\n\t1\t", &[b'x'; gui::MAX_MENUS][..]].concat();
    for (menus, answer) in [
        (&b"F\n\t1\tA\n"[..], 0),
        (b"", 0),
        (b"F\n\t0\tA\tCtrl+A\n\t-\n\t65535\tB\nEmpty", 0),
        (&long[..gui::MAX_MENUS], 0),
        (&long, Errno::TooBig as u32),
        (b"\t1\tno title\n", invalid),
        (b"\n", invalid),
        (b"two\ttitles\n", invalid),
        (b"F\n\n", invalid),
        (b"F\n\t\n", invalid),
        (b"F\n\t1\n", invalid),
        (b"F\n\t1\t\n", invalid),
        (b"F\n\tx\tA\n", invalid),
        (b"F\n\t-1\tA\n", invalid),
        (b"F\n\t65536\tA\n", invalid),
        (b"F\n\t1\tA\tB\tC\n", invalid),
        (b"F\n\t1\tA\x07\n", invalid),
        (b"F\n\t1\t\xFF\n", invalid),
    ] {
        data[..menus.len()].copy_from_slice(menus);
        let mut m = user::message(gui::MENU, [id, 0, 0], &mut data, menus.len());
        call(fd, &mut m, 2000).unwrap();
        assert_eq!(m.op, answer, "{}", String::from_utf8_lossy(menus));
    }
    let mut m = user::message(gui::CLOSE, [id, 0, 0], &mut data, 0);
    call(fd, &mut m, 2000).unwrap();
    [events, writer, small, file, fd].iter().for_each(|&fd| close(fd).unwrap());

    // Windows come and go without a trace.
    let open_one = || assert_eq!(wait(spawn(ME, "brief-window").unwrap()).unwrap().1, 0);
    // The first ones make heaps grow, which stays. As many as are measured.
    (0..30).for_each(|_| open_one());
    sleep_ms(300);
    let before = free_kib();
    (0..30).for_each(|_| open_one());
    sleep_ms(300);
    let after = free_kib();
    // Each window has 234 KiB. Heaps may still grow by a 64 KiB chunk or two.
    assert!(after + 136 >= before, "free memory fell from {before} to {after} KiB");
    write_file("/disk/rude.txt", b"the desktop stood firm\n").unwrap();
    obedient_window("It stood firm") // for the test to see; stays until it is closed
}

/// Run by tests/features/clipboard.py, twice at the same time. `args` is its
/// title; it then does what keys ask for, and shows the outcome in the title.
fn obedient_window(args: &str) -> i64 {
    let w = ui::Window::open_with(args, 300, 200, gui::HOVER).unwrap();
    w.present();
    loop {
        match w.event(FOREVER) {
            Some(Event::Close) => return 0,
            // Without the keyboard, the clipboard is off limits.
            Some(Event::Focus(false)) => {
                assert_eq!(w.copy("stolen"), Err(Errno::Denied));
                assert_eq!(w.paste(), Err(Errno::Denied));
                w.set_title(&format!("{args} was refused"));
            }
            Some(Event::Key { ch: Some('c'), .. }) => {
                w.copy(&format!("from {args}: ação")).unwrap();
                w.set_title(&format!("{args} copied"));
            }
            Some(Event::Key { ch: Some('v'), .. }) => w.set_title(&format!("{args} got {:?}", w.paste().unwrap())),
            // As much as fits, and more
            Some(Event::Key { ch: Some('l'), .. }) => {
                let long = "x".repeat(MAX_MESSAGE);
                w.copy(&long).unwrap();
                assert_eq!(w.copy(&format!("{long}x")), Err(Errno::TooBig));
                assert!(w.paste().unwrap() == long);
                w.set_title(&format!("{args} copied a lot"));
            }
            // Do not look at events for a while, then count those of motion.
            Some(Event::Key { ch: Some('z'), .. }) => {
                w.set_title(&format!("{args} sleeps"));
                sleep_ms(3000);
                let mut seen = Vec::new();
                while let Some(e) = w.event(100) {
                    if let Event::Hover { x, y } = e {
                        seen.push((x, y));
                    }
                }
                w.set_title(&format!("{args} saw {} {:?}", seen.len(), seen.last()));
            }
            Some(Event::Hover { x, y }) => w.set_title(&format!("{args} hover {x} {y}")),
            Some(Event::RightDown { x, y }) => w.set_title(&format!("{args} right {x} {y}")),
            _ => {}
        }
    }
}

/// Run by tests/features/windows.py. Its title says how large it is, and a
/// line along the edges of its picture shows it. Keys make it behave badly.
fn resizable_window(args: &str) -> i64 {
    let (name, bare) = args.strip_prefix("bare ").map_or((args, 0), |name| (name, gui::NO_TITLE_BAR));
    let options = gui::RESIZABLE | gui::min_size(200, 150) | bare;
    let mut w = ui::Window::open_with(name, 300, 200, options).unwrap();
    let show = |w: &mut ui::Window| {
        let all = ui::rect(0, 0, w.w, w.h);
        w.canvas().fill(all, ui::color::DANGER);
        w.canvas().fill(all.grow(-4), ui::color::PAPER);
        w.present();
        w.set_title(&format!("{name} {}x{}", w.w, w.h));
    };
    show(&mut w);
    let mut deaf = false;
    loop {
        match w.event(FOREVER) {
            Some(Event::Close) => return 0,
            Some(Event::Resize { w: width, h }) if !deaf => {
                w.resize(width, h);
                show(&mut w);
            }
            // Never answer `Resize` again.
            Some(Event::Key { ch: Some('d'), .. }) => {
                deaf = true;
                w.set_title(&format!("{name} is deaf"));
            }
            Some(Event::Key { ch: Some('h'), .. }) => {
                w.set_pointer(gui::shape::HAND);
                w.set_title(&format!("{name} has a hand"));
            }
            // Do not look at events for a while, then count the sizes.
            Some(Event::Key { ch: Some('z'), .. }) => {
                w.set_title(&format!("{name} sleeps"));
                sleep_ms(3000);
                let mut seen = Vec::new();
                while let Some(e) = w.event(300) {
                    if let Event::Resize { w: width, h } = e {
                        seen.push((width, h));
                        w.resize(width, h);
                        w.present();
                    }
                }
                w.set_title(&format!("{name} saw {} {:?}", seen.len(), seen.last().unwrap()));
            }
            _ => {}
        }
    }
}

/// Run by tests/features/dock.py: two windows, whose titles say what was chosen
/// from their menus. Keys make the program behave badly.
fn windows_with_menus(name: &str) -> i64 {
    let windows = [1, 2].map(|n| {
        let w = ui::Window::open(&format!("{name} {n}"), 240, 160).unwrap();
        w.present();
        w.set_menus(&format!("Things\n\t{n}\tFirst\tCtrl+K\n\t0\tNever\n\t-\n\t{n}0\tLast\nMore\n\t7\tSeven\n")).unwrap();
        w
    });
    loop {
        let mut items = [0, 1].map(|i| PollItem { fd: windows[i].events_fd(), ready: 0 });
        poll(&mut items, FOREVER).unwrap();
        for (w, n) in windows.iter().zip(1..).filter(|(_, n)| items[n - 1].ready != 0) {
            let say = |what: &str| w.set_title(&format!("{name} {n} {what}"));
            match w.event(0) {
                Some(Event::Close) => return 0,
                Some(Event::Menu(id)) => say(&format!("menu {id}")),
                Some(Event::Key { ch: Some('k'), mods: gui::CTRL, .. }) => say("key"),
                // The menus from before stay.
                Some(Event::Key { ch: Some('b'), .. }) => {
                    assert_eq!(w.set_menus("Things\n\tno number\n"), Err(Errno::Invalid));
                    assert_eq!(w.set_menus(&"x".repeat(MAX_MESSAGE)), Err(Errno::TooBig));
                    say("was refused");
                }
                // More than fit on the screen
                Some(Event::Key { ch: Some('l'), .. }) => {
                    let items: String = (1..=60).map(|i| format!("\t{i}\tItem {i}\n")).collect();
                    w.set_menus(&format!("Long\n{items}")).unwrap();
                    say("has more");
                }
                Some(Event::Key { ch: Some('z'), .. }) => {
                    say("sleeps");
                    sleep_ms(8000);
                }
                _ => {}
            }
        }
    }
}

/// Run by tests/features/dock.py and appearance.py: as if so many applications
/// were installed. The first one has an icon, and that of the second is damaged.
fn install_copies(n: u64) -> i64 {
    let program = read_file("/bin/calculator", 1 << 20).unwrap();
    mkdir("/disk/apps").unwrap();
    for i in 10..10 + n {
        let dir = format!("/disk/apps/copy{i}");
        mkdir(&dir).unwrap();
        mkdir(&format!("{dir}/b")).unwrap();
        write_file(&format!("{dir}/b/copy{i}"), &program).unwrap();
        write_file(&format!("{dir}/manifest"), format!("name = Copy {i}\nslot = b\n").as_bytes()).unwrap();
    }
    let icon = picture::encode(64, 64, &[0xD01060; 64 * 64], false);
    write_file("/disk/apps/copy10/b/icon.png", &icon).unwrap();
    write_file("/disk/apps/copy11/b/icon.png", &icon[..icon.len() / 2]).unwrap();
    0
}

fn killing() {
    for what in ["loop", "sleep", "wait-forever"] {
        let pid = spawn(ME, what).unwrap();
        sleep_ms(20);
        let start = uptime_ms();
        kill(pid).unwrap();
        assert_eq!(wait(pid), Ok((pid, KILLED_ON_REQUEST)), "{what}");
        assert!(uptime_ms() - start < 100, "{what} was slow to end");
        assert_eq!(kill(pid), Err(Errno::NotFound));
    }
    assert_eq!(kill(0), Err(Errno::Denied));
    assert_eq!(kill(1), Err(Errno::Denied));
}

/// (pid, starts, interrupts) of the disk driver
fn disk_driver() -> [u64; 3] {
    let fd = open("/sys/devices", O_READ).unwrap();
    let mut buf = [0; 2048];
    let n = read(fd, &mut buf).unwrap();
    close(fd).unwrap();
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    // The machine has an IDE controller even if its disk is on another.
    let find = |name: &str| text.lines().find(|l| l.strip_prefix("process ").is_some_and(|l| l.starts_with(name)));
    let line = find("nvme running").or(find("ahci running")).or(find("ide running")).expect("no driver process");
    ["pid ", "starts ", "interrupts "]
        .map(|key| line.split(key).nth(1).unwrap().split(' ').next().unwrap().parse().unwrap())
}

/// In test mode the driver fails in the middle of writing a block that starts
/// with "CHAOS <how>", once. The write must succeed all the same.
fn driver_failures() {
    let [_, starts, interrupts] = disk_driver();
    assert!(interrupts > 0, "the driver gets no interrupts");
    let stamp = uptime_ms() + (pid() << 32);
    let mut block = [0u8; 4096];
    let faults = ["panic", "hang", "garbage", "wild", "port"];
    for (k, how) in faults.iter().enumerate() {
        (16..4096).for_each(|i| block[i] = pattern(i + k));
        block[..16].fill(0);
        block[..6].copy_from_slice(b"CHAOS ");
        block[6..6 + how.len()].copy_from_slice(how.as_bytes());
        block[16..24].copy_from_slice(&stamp.to_le_bytes());
        let fd = open("/disk/chaos", O_WRITE | O_CREATE | O_TRUNC).unwrap();
        assert_eq!(write(fd, &block), Ok(4096), "{how}");
        close(fd).unwrap();
        assert_eq!(disk_driver()[1], starts + k as u64 + 1, "{how} did not end the driver");
        assert!(on_disk(&block), "{how}: the block on the disk is damaged");
        unlink("/disk/chaos").unwrap();
    }
    // Killed from outside, while idle and while busy
    for _ in 0..5 {
        kill(disk_driver()[0]).unwrap();
        files("/disk");
    }
    println!("    the driver was restarted {} times", disk_driver()[1] - starts);
}

/// For the tests of disk drivers: kill the driver again and again while another
/// program writes files, then compare them.
fn disk_stress() -> i64 {
    let writer = spawn(ME, "disk-writer").unwrap();
    let (mut kills, mut written) = (0, 0);
    let code = loop {
        sleep_ms(1);
        let mut code = 0i64;
        if syscall(Sys::TryWait, [writer, &raw mut code as u64, 0, 0]).is_ok() {
            break code;
        }
        // Each has to do some work first: the kernel gives up on a driver that
        // ends again and again without any.
        let size = list_dir("/disk").unwrap().iter().map(|f| f.2).sum::<u64>();
        if size != written {
            written = size;
            // Listing the files has waited for the driver. Now let it get into
            // the middle of something.
            sleep_ms(20 + kills * 37 % 90);
            kills += kill(disk_driver()[0]).is_ok() as u64;
        }
    };
    assert_eq!(code, 0, "writing failed");
    let mut block = [0; 4096];
    for n in 0..STRESS_FILES {
        let fd = with_number("/disk/stress", n, |p| open(p, O_READ)).unwrap();
        for k in 0..STRESS_BLOCKS {
            assert_eq!(read(fd, &mut block), Ok(4096));
            assert!((0..4096).all(|i| block[i] == stress_byte(n, k, i)), "file {n}, block {k} is damaged");
        }
        close(fd).unwrap();
        with_number("/disk/stress", n, unlink).unwrap();
    }
    println!("files survived {kills} ends of the disk driver");
    0
}
const STRESS_FILES: u64 = 3;
/// More than the kernel's cache holds
const STRESS_BLOCKS: usize = 600;
fn stress_byte(file: u64, block: usize, i: usize) -> u8 {
    (i * 31 + block * 7 + block / 256 * 3 + file as usize * 101) as u8
}
fn disk_writer() -> i64 {
    let mut block = [0; 4096];
    for n in 0..STRESS_FILES {
        let fd = with_number("/disk/stress", n, |p| open(p, O_WRITE | O_CREATE | O_TRUNC)).unwrap();
        for k in 0..STRESS_BLOCKS {
            (0..4096).for_each(|i| block[i] = stress_byte(n, k, i));
            write_all(fd, &block).unwrap();
        }
        close(fd).unwrap();
    }
    0
}
/// Adler-32 of a whole disk, read in the largest pieces
fn checksum(path: &str) -> i64 {
    let fd = open(path, O_READ).unwrap();
    let mut buf = [0; MAX_MESSAGE];
    let (mut a, mut b, mut len) = (1, 0, 0);
    loop {
        match read(fd, &mut buf) {
            Ok(0) => break,
            Ok(n) => {
                len += n;
                for &byte in &buf[..n] {
                    a = (a + byte as u32) % 65521;
                    b = (b + a) % 65521;
                }
            }
            Err(e) => {
                println!("{path}: {e:?} at {len}");
                return 1;
            }
        }
    }
    println!("{path}: {len} bytes, checksum {:08x}", b << 16 | a);
    0
}

/// Look for a block on the raw disk, bypassing the file system and its cache.
fn on_disk(block: &[u8; 4096]) -> bool {
    let fd = open("/dev/disk0", O_READ).unwrap();
    let mut buf = [0; 4096];
    let mut found = false;
    while !found && read(fd, &mut buf).unwrap() == 4096 {
        found = buf == *block;
    }
    close(fd).unwrap();
    found
}

fn pattern(i: usize) -> u8 {
    (i * 31 + i / 4096 * 7) as u8
}

fn files(dir: &str) {
    let path = |buf: &'static mut [u8; 64], name: &str| -> &'static str {
        buf[..dir.len()].copy_from_slice(dir.as_bytes());
        buf[dir.len()..dir.len() + name.len()].copy_from_slice(name.as_bytes());
        core::str::from_utf8(&buf[..dir.len() + name.len()]).unwrap()
    };
    static mut NAMES: [[u8; 64]; 3] = [[0; 64]; 3];
    let [a, b, c] = unsafe { &mut *(&raw mut NAMES) };
    let (sub, file, dots) = (path(a, "/sub"), path(b, "/sub/file"), path(c, "/sub/../sub/./file"));
    let _ = (unlink(file), unlink(sub)); // left over from an interrupted run

    mkdir(sub).unwrap();
    assert_eq!(mkdir(sub), Err(Errno::Exists));
    assert_eq!(open(file, O_READ), Err(Errno::NotFound));

    // Large enough to need indirect blocks on disk; odd-sized writes.
    const SIZE: usize = 150_000;
    let fd = open(file, O_READ | O_WRITE | O_CREATE).unwrap();
    let mut buf = [0; 3001];
    let mut at = 0;
    while at < SIZE {
        let n = buf.len().min(SIZE - at);
        (0..n).for_each(|i| buf[i] = pattern(at + i));
        write_all(fd, &buf[..n]).unwrap();
        at += n;
    }
    // Overwrite in the middle, across a block boundary, and leave a hole.
    seek(fd, 8190).unwrap();
    write_all(fd, b"HELLO").unwrap();
    seek(fd, SIZE as u64 + 10_000).unwrap();
    write_all(fd, b"END").unwrap();
    close(fd).unwrap();

    let fd = open(dots, O_READ).unwrap();
    let mut at = 0;
    loop {
        let n = read(fd, &mut buf).unwrap();
        if n == 0 {
            break;
        }
        for (i, &got) in buf[..n].iter().enumerate() {
            let i = at + i;
            let want = match i {
                8190..=8194 => b"HELLO"[i - 8190],
                _ if i < SIZE => pattern(i),
                _ if i < SIZE + 10_000 => 0,
                _ => b"END"[i - SIZE - 10_000],
            };
            assert_eq!(got, want, "byte {i}");
        }
        at += n;
    }
    assert_eq!(at, SIZE + 10_003);
    assert_eq!(write(fd, b"x"), Err(Errno::Denied)); // opened for reading
    close(fd).unwrap();

    assert_eq!(unlink(sub), Err(Errno::NotEmpty));
    let fd = open(sub, O_READ).unwrap();
    let e = read_dir(fd).unwrap().unwrap();
    assert_eq!((&e.name[..e.name_len as usize], e.size), (&b"file"[..], at as u64));
    assert!(read_dir(fd).unwrap().is_none());
    close(fd).unwrap();

    let fd = open(file, O_WRITE | O_TRUNC).unwrap();
    close(fd).unwrap();
    let fd = open(file, O_READ).unwrap();
    assert_eq!(read(fd, &mut buf), Ok(0));
    close(fd).unwrap();
    unlink(file).unwrap();
    unlink(sub).unwrap();
    assert_eq!(unlink(sub), Err(Errno::NotFound));
}

fn moving() {
    let has = |path: &str, want: &[u8]| {
        let fd = open(path, O_READ).unwrap();
        let mut buf = [0; 16];
        let n = read(fd, &mut buf).unwrap();
        close(fd).unwrap();
        assert_eq!(&buf[..n], want, "{path}");
    };
    macro_rules! check {
        ($dir:literal) => {{
            let (a, b, sub, deep) = (concat!($dir, "/a"), concat!($dir, "/b"), concat!($dir, "/sub"), concat!($dir, "/sub/deep"));
            let inside = concat!($dir, "/sub/deep/b");
            for left_over in [a, b, inside, deep, concat!($dir, "/moved/b"), concat!($dir, "/moved"), sub] {
                let _ = unlink(left_over);
            }
            write_file(a, b"new").unwrap();
            write_file(b, b"old contents").unwrap();
            let free = disk_info(b).unwrap().free;
            rename(a, a).unwrap();
            rename(a, b).unwrap();
            has(b, b"new");
            assert_eq!(open(a, O_READ), Err(Errno::NotFound));
            assert!(disk_info(b).unwrap().free > free, "the replaced file still takes space");

            mkdir(sub).unwrap();
            mkdir(deep).unwrap();
            rename(b, inside).unwrap();
            assert_eq!(rename(sub, concat!($dir, "/sub/deep/sub")), Err(Errno::Invalid));
            assert_eq!(rename(sub, concat!($dir, "/sub/../sub/x")), Err(Errno::Invalid));
            assert_eq!(rename(inside, sub), Err(Errno::Exists));
            assert_eq!(rename(b, a), Err(Errno::NotFound));
            assert_eq!(rename(inside, concat!($dir, "/no/b")), Err(Errno::NotFound));
            rename(deep, concat!($dir, "/moved")).unwrap();
            has(concat!($dir, "/moved/b"), b"new");

            let info = file_info(concat!($dir, "/moved/b")).unwrap();
            assert_eq!((info.size, info.is_dir), (3, 0));
            assert_eq!(file_info(sub).unwrap().is_dir, 1);
            assert_eq!(file_info(a).err(), Some(Errno::NotFound));
            let space = disk_info(sub).unwrap();
            assert!(space.free > 0 && space.free < space.total);
            unlink(concat!($dir, "/moved/b")).unwrap();
            unlink(concat!($dir, "/moved")).unwrap();
            unlink(sub).unwrap();
        }};
    }
    check!("/tmp");
    check!("/disk");

    // Where it cannot work
    write_file("/tmp/a", b"x").unwrap();
    write_file("/disk/a", b"y").unwrap();
    assert_eq!(rename("/tmp/a", "/disk/a"), Err(Errno::OtherFileSystem));
    assert_eq!(rename("/disk/a", "/tmp/b"), Err(Errno::OtherFileSystem));
    assert_eq!(rename("/dev/null", "/dev/nothing"), Err(Errno::Denied));
    for root in ["/", "/disk", "/dev"] {
        assert_eq!(rename(root, "/elsewhere"), Err(Errno::Busy));
        assert_eq!(rename("/tmp/a", root), Err(Errno::Busy));
    }
    assert_eq!(rename("tmp/a", "/tmp/b"), Err(Errno::Invalid));
    assert_eq!(disk_info("/dev").err(), Some(Errno::Denied));
    // An open file cannot be replaced on a disk, but it can be moved.
    write_file("/disk/b", b"z").unwrap();
    let fd = open("/disk/b", O_READ).unwrap();
    assert_eq!(rename("/disk/a", "/disk/b"), Err(Errno::Busy));
    rename("/disk/b", "/disk/c").unwrap();
    let mut buf = [0; 4];
    assert_eq!(read(fd, &mut buf), Ok(1));
    close(fd).unwrap();

    // Times agree with the clock. Whether the date is right, tests/features/files.py checks.
    let clock = read_text("/dev/clock").unwrap();
    let number = |at: usize| clock[at..at + 2].parse::<u64>().unwrap();
    let now = (number(11) * 60 + number(14)) * 60 + number(17);
    let age = (now + 86400 - file_info("/disk/c").unwrap().modified % 86400) % 86400;
    assert!(age < 10, "{age} seconds old at {clock}");
    for path in ["/tmp/a", "/disk/a", "/disk/c"] {
        unlink(path).unwrap();
    }

    // Beyond what one list of blocks can hold, with a hole before
    let fd = open("/disk/large", O_READ | O_WRITE | O_CREATE).unwrap();
    for at in [5 << 20, (1 << 30) + 1, u32::MAX as u64 - 4] {
        seek(fd, at).unwrap();
        write_all(fd, b"far").unwrap();
        seek(fd, at).unwrap();
        assert_eq!(read(fd, &mut buf).map(|n| n >= 3), Ok(true));
        assert_eq!(&buf[..3], b"far");
    }
    seek(fd, u32::MAX as u64).unwrap();
    assert_eq!(write(fd, b"x"), Err(Errno::TooBig));
    close(fd).unwrap();
    unlink("/disk/large").unwrap();
}

/// For tests/features/files.py, which cuts the power while this runs. First
/// checks what the last run left: a file that was saved over and over is
/// complete and at least as new as `saved`, the last one that was reported; and
/// after deleting everything, no space is missing.
fn power(saved: u64) -> i64 {
    const ALL: [&str; 6] =
        ["/disk/power/new", "/disk/power/dir/big", "/disk/power/big", "/disk/power/dir", "/disk/power/save", "/disk/power"];
    let mut buf = [0; 60_000];
    // Contents and length depend on the round.
    let fill = |buf: &mut [u8], n: u64| -> usize {
        let len = 8 + (n * 7919 % 59_000) as usize;
        buf[..8].copy_from_slice(&n.to_le_bytes());
        (8..len).for_each(|i| buf[i] = pattern(i + n as usize));
        len
    };
    let mut last = 0;
    if let Ok(fd) = open("/disk/power/save", O_READ) {
        let size = file_info("/disk/power/save").unwrap().size as usize;
        let mut done = 0;
        while done < size {
            done += read(fd, &mut buf[done..size]).unwrap();
        }
        close(fd).unwrap();
        last = u64::from_le_bytes(buf[..8].try_into().unwrap());
        let mut want = [0; 60_000];
        let len = fill(&mut want, last);
        assert!(buf[..size] == want[..len], "round {last} is damaged");
    }
    assert!(last >= saved, "round {saved} was saved, but found {last}");
    for path in ALL {
        match unlink(path) {
            Ok(()) | Err(Errno::NotFound) => {}
            Err(e) => panic!("{path}: {e:?}"),
        }
    }
    // The first run notes how much is free.
    let _ = open("/disk/free", O_WRITE | O_CREATE).map(close);
    let mut noted = [0; 8];
    let fd = open("/disk/free", O_READ | O_WRITE).unwrap();
    if read(fd, &mut noted).unwrap() == 0 {
        write_all(fd, &[0; 8]).unwrap(); // takes space itself
        noted = disk_info("/disk").unwrap().free.to_le_bytes();
        seek(fd, 0).unwrap();
        write_all(fd, &noted).unwrap();
    }
    close(fd).unwrap();
    assert_eq!(disk_info("/disk").unwrap().free, u64::from_le_bytes(noted), "space was lost");
    println!("intact after round {last}");

    mkdir("/disk/power").unwrap();
    for n in last + 1.. {
        let len = fill(&mut buf, n);
        write_file("/disk/power/new", &buf[..len]).unwrap();
        rename("/disk/power/new", "/disk/power/save").unwrap();
        println!("saved {n}.");
        mkdir("/disk/power/dir").unwrap();
        for _ in 0..3 {
            let fd = open("/disk/power/big", O_WRITE | O_CREATE).unwrap();
            seek(fd, n % 5 * 1_500_000).unwrap();
            write_all(fd, &buf).unwrap();
            close(fd).unwrap();
        }
        rename("/disk/power/big", "/disk/power/dir/big").unwrap();
        close(open("/disk/power/dir/big", O_WRITE | O_TRUNC).unwrap()).unwrap();
        unlink("/disk/power/dir/big").unwrap();
        unlink("/disk/power/dir").unwrap();
    }
    0
}

fn full_disk() {
    let block = [9; 4096];
    let fill = || {
        let mut total = 0;
        for n in 0..8 {
            let fd = with_number("/disk/fill", n, |p| open(p, O_WRITE | O_CREATE)).unwrap();
            while let Ok(k) = write(fd, &block) {
                total += k;
                if k < block.len() {
                    break;
                }
            }
            close(fd).unwrap();
        }
        assert_eq!(with_number("/disk/fill", 7, |p| open(p, O_WRITE).and_then(|fd| {
            seek(fd, 1 << 20)?;
            let r = write(fd, b"x");
            close(fd)?;
            r
        })), Err(Errno::NoSpace));
        for n in 0..8 {
            with_number("/disk/fill", n, unlink).unwrap();
        }
        total
    };
    // If deleting gave back all space, a second round fits just as much.
    let first = fill();
    assert_eq!(fill(), first, "disk space was lost");
    println!("    filled and freed {} KiB twice", first / 1024);
}

fn free_kib() -> u64 {
    let fd = open("/sys/memory", O_READ).unwrap();
    let mut buf = [0; 128];
    let n = read(fd, &mut buf).unwrap();
    close(fd).unwrap();
    let text = core::str::from_utf8(&buf[..n]).unwrap();
    text.split("free ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()
}

fn leaks() {
    let round = || {
        for what in ["exit 0", "null", "overflow", "orphan-maker", "leaver"] {
            run(what);
        }
        files("/tmp");
        files("/disk");
        sleep_ms(30); // let the kernel collect the orphan
    };
    (0..3).for_each(|_| round()); // fill caches first
    let before = free_kib();
    (0..20).for_each(|_| round());
    let after = free_kib();
    assert!(after + 16 >= before, "free memory fell from {before} to {after} KiB");
}

/// Shows whether data survives a restart; the test script compares two boots.
fn count_boots() -> u64 {
    let fd = open("/disk/boots", O_READ | O_WRITE | O_CREATE).unwrap();
    let mut n = [0; 8];
    read(fd, &mut n).unwrap();
    let count = u64::from_le_bytes(n) + 1;
    seek(fd, 0).unwrap();
    write_all(fd, &count.to_le_bytes()).unwrap();
    close(fd).unwrap();
    count
}
