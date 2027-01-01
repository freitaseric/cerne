//! Checks the kernel's promises from the outside, as an ordinary program.
//! With an argument, it plays one of the badly behaved children instead.
#![no_std]
#![no_main]
use core::arch::asm;
use core::hint::black_box;
use user::*;

entry!(main);

const ME: &str = "/bin/selftest";
const KERNEL_ADDRESS: u64 = 0xFFFF_FFFF_8010_0000;

fn main(args: &str) -> i64 {
    if !args.is_empty() {
        return child(args);
    }
    let tests: [(&str, fn()); 14] = [
        ("bad pointers are refused", bad_pointers),
        ("bad programs are refused", bad_programs),
        ("misbehaving programs die alone", isolation),
        ("busy programs are preempted", preemption),
        ("cpu shares follow weights", shares),
        ("sse registers survive switches", registers),
        ("quotas hold", quotas),
        ("programs exchange messages", messages),
        ("programs can be killed", killing),
        ("files in memory", || files("/tmp")),
        ("files on disk", || files("/disk")),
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
            "sse" => return sse(n),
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
    // These use the whole CPU and make a system call only now and then.
    let end = uptime_ms() + 700;
    let pids = [0; 3].map(|_| with_number("spin", end, |a| spawn(ME, a)).unwrap());
    let mut worst = 0;
    for _ in 0..20 {
        let before = uptime_ms();
        sleep_ms(20);
        worst = worst.max(uptime_ms() - before);
    }
    assert!(worst < 100, "a 20 ms sleep took {worst} ms");
    for p in pids {
        assert!(wait(p).unwrap().1 > 0, "a program never ran");
    }
}

fn shares() {
    let end = uptime_ms() + 1500;
    let normal = with_number("spin", end, |a| spawn(ME, a)).unwrap();
    let low = with_number("spin-low", end, |a| spawn(ME, a)).unwrap();
    let (n, l) = (wait(normal).unwrap().1, wait(low).unwrap().1);
    println!("    weight 64 : 16 gave work {n} : {l}");
    assert!(n > 3 * l && n < 5 * l, "expected about 4 to 1");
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
    let mut fds = [0; 13];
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

fn messages() {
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
    m.data = KERNEL_ADDRESS;
    m.len = 8;
    assert_eq!(call(client, &mut m, 50), Err(Errno::Fault));
    m.len = MAX_MESSAGE as u64 + 1;
    assert_eq!(call(client, &mut m, 50), Err(Errno::TooBig));
    assert_eq!(syscall(Sys::Call, [client, KERNEL_ADDRESS, 50, 0]), Err(Errno::Fault));
    close(server).unwrap();
    close(client).unwrap();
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
    let line = text.lines().find(|l| l.starts_with("process ide running")).expect("no driver process");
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
        for what in ["exit 0", "null", "overflow", "orphan-maker"] {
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
