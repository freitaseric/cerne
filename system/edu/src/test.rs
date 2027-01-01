//! The other side: uses the driver, kills it, and looks for damage.
use crate::{COPY, CRASH, INTO, STATE};
use user::*;

const ROUNDS: u64 = 30;
/// Enough to get hold of every page that a driver sets free.
const GUARD: usize = 1 << 20;
const QUIET: u8 = 0x5A;

pub fn main(args: &str) -> i64 {
    if let Some(name) = args.strip_prefix("copy ") {
        copy(connect_soon(name), 1);
        return 0;
    }
    let name = args;
    let driver = connect_soon(name);
    for seed in 0..3 {
        copy(driver, seed);
    }
    assert_eq!(state(driver)[0], 6, "two interrupts for each copy");
    println!("ok  {name}: DMA and interrupts");

    // The driver has to hear us while it waits for the device.
    let child = spawn("/bin/edu", &alloc::format!("copy {name}")).unwrap();
    let start = uptime_ms();
    while state(driver)[1] == 0 {
        assert!(uptime_ms() - start < 2000, "no transfer, or the driver did not listen during it");
    }
    assert_eq!(wait(child).unwrap().1, 0);
    println!("ok  {name}: requests during a transfer");

    // Memory from another process, which lets go of it too early
    into(driver);
    look_for_damage();
    assert_eq!(state(driver)[1], 0);
    close(driver).unwrap();
    println!("ok  {name}: memory outlives its owners during a transfer");

    for how in 0..3 {
        let driver = connect_soon(name);
        into(driver);
        assert_eq!(call(driver, &mut message(CRASH, [how, 0, 0], &mut [], 0), 2000), Err(Errno::PeerGone), "crash {how}");
        close(driver).unwrap();
        close(connect_soon(name)).unwrap();
        look_for_damage();
    }
    println!("ok  {name}: crashes during a transfer");

    let round = |n: u64| {
        let driver = connect_soon(name);
        let pid = state(driver)[2];
        if n % 2 == 0 {
            into(driver);
        } else {
            let mut buf = [0xC3; 4096];
            assert_eq!(call(driver, &mut message(COPY, [0; 3], &mut buf, 4096), 1), Err(Errno::TimedOut));
        }
        sleep_ms(n * 37 % 90);
        kill(pid).unwrap();
        let mut m = message(STATE, [0; 3], &mut [], 0);
        while call(driver, &mut m, 2000) != Err(Errno::PeerGone) {}
        close(driver).unwrap();
        // As soon as the next one is there, the pages of the last are free.
        close(connect_soon(name)).unwrap();
        look_for_damage();
        let driver = connect_soon(name);
        assert_ne!(state(driver)[2], pid);
        copy(driver, n as usize);
        close(driver).unwrap();
    };
    (0..4).for_each(round); // fill caches first
    let before = free_kib();
    (0..ROUNDS).for_each(round);
    let after = free_kib();
    assert!(after + 16 >= before, "free memory fell from {before} to {after} KiB");
    println!("ok  {name}: killed {ROUNDS} times during a transfer, {before} KiB free before, {after} after");
    0
}

fn connect_soon(name: &str) -> u64 {
    for _ in 0..1000 {
        match connect(name) {
            Err(Errno::NotFound) => sleep_ms(5),
            other => return other.unwrap(),
        }
    }
    panic!("no {name}");
}
fn state(driver: u64) -> [u64; 3] {
    let mut m = message(STATE, [0; 3], &mut [], 0);
    call(driver, &mut m, 2000).unwrap();
    assert_eq!(m.op, 0);
    m.args
}
fn copy(driver: u64, seed: usize) {
    let mut buf = [0; 4096];
    let pattern = |i: usize| (i * 7 + i / 256 + seed) as u8 | 1;
    (0..4096).for_each(|i| buf[i] = pattern(i));
    let mut m = message(COPY, [0; 3], &mut buf, 4096);
    call(driver, &mut m, 2000).unwrap();
    assert_eq!((m.op, m.len), (0, 4096));
    assert!((0..4096).all(|i| buf[i] == pattern(i)), "the data was damaged");
}
/// Have the device write to memory that is given up at once.
fn into(driver: u64) {
    let memory = create_memory(4096).unwrap();
    let mut m = message(INTO, [0; 3], &mut [], 0);
    m.handles[0] = memory;
    call(driver, &mut m, 2000).unwrap();
    assert_eq!(m.op, 0);
    close(memory).unwrap();
}
/// Take the pages that are free, and see whether someone still writes to them.
fn look_for_damage() {
    let memory = create_memory(GUARD as u64).unwrap();
    let p = map_memory(memory, GUARD as u64).unwrap();
    close(memory).unwrap();
    unsafe {
        p.write_bytes(QUIET, GUARD);
        sleep_ms(130); // longer than a transfer
        let bytes = core::slice::from_raw_parts(p, GUARD);
        let damaged = bytes.iter().filter(|&b| core::ptr::read_volatile(b) != QUIET).count();
        assert_eq!(damaged, 0, "a device wrote to memory that was not its own");
        unmap_memory(p).unwrap();
    }
}
fn free_kib() -> u64 {
    let text = read_text("/sys/memory").unwrap();
    text.split("free ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()
}
