//! The other side: plays what tests/features/audio.py then looks for in the
//! recording, and checks what the driver says about it.
use alloc::{format, string::String, vec, vec::Vec};
use ::audio::resample::sin;
use user::audio::*;
use user::*;

/// Frames in 100 ms
const PART: usize = 4800;

/// A sine for each channel, the same in the Python part
struct Tone {
    /// One round of it, after which it begins again
    samples: Vec<i16>,
    channels: usize,
    at: usize,
}
impl Tone {
    fn new(rate: usize, hz: &[usize], amplitude: f64) -> Self {
        let round = rate / 10; // so only multiples of 10 Hz
        let angle = |i: usize, hz: usize| 2.0 * core::f64::consts::PI * (i * hz % rate) as f64 / rate as f64 + 0.3;
        let value = |i, hz| {
            let v = amplitude * sin(angle(i, hz));
            (v + if v < 0.0 { -0.5 } else { 0.5 }) as i16
        };
        let samples = (0..round).flat_map(|i| hz.iter().map(move |&hz| value(i, hz))).collect();
        Self { samples, channels: hz.len(), at: 0 }
    }
    fn next(&mut self, frames: usize) -> Vec<i16> {
        let start = self.at;
        self.at += frames * self.channels;
        (start..self.at).map(|i| self.samples[i % self.samples.len()]).collect()
    }
}

/// Begins each part of the recording: this level for 100 ms
fn mark(n: i16) {
    let mut s = Stream::open(48_000, 1).unwrap();
    s.write(&[20_000 + 100 * n; PART]).unwrap();
    s.finish().unwrap();
}

fn play(s: &mut Stream, tone: &mut Tone, ms: usize, rate: usize) {
    let samples = tone.next(ms * rate / 1000);
    s.write(&samples).unwrap();
}

/// The driver's number of starts, its interrupts, and its process
fn driver() -> [u64; 3] {
    let text = read_text("/sys/devices").unwrap();
    let all = text.lines().filter(|l| l.starts_with("process audio "));
    let number = |line: &str, what: &str| line.split_once(what).unwrap().1.trim().split(' ').next().unwrap().parse().unwrap();
    // The busiest one, as another may have nothing to play on
    all.map(|l| [number(l, "starts"), number(l, "interrupts"), number(l, "pid")]).max_by_key(|d| d[1]).unwrap()
}

pub fn main(args: &str) -> i64 {
    let (what, rest) = args.split_once(' ').unwrap_or((args, ""));
    match what {
        // Until somebody ends it
        "tone" => {
            let mut s = Stream::open(48_000, 1).unwrap();
            let mut tone = Tone::new(48_000, &[rest.parse().unwrap()], 8000.0);
            loop {
                play(&mut s, &mut tone, 100, 48_000);
            }
        }
        "busy" => loop {
            core::hint::spin_loop();
        },
        // For trying it by hand: volume [0-100]
        "volume" => match rest.parse() {
            Ok(v) => println!("{:?}", set_system_volume(v)),
            Err(_) => println!("{:?}", system_volume()),
        },
        "none" => {
            assert_eq!(Stream::open(48_000, 2).err(), Some(Errno::NotFound));
            assert_eq!(system_volume(), Err(Errno::NotFound));
            println!("ok  no sound");
        }
        "short" => {
            tones();
            sleep_ms(300); // QEMU has not recorded the end yet
            println!("audio: {:?}", statistics().unwrap());
        }
        "load" => load(),
        _ => {
            tones();
            together();
            volumes();
            rates();
            pauses();
            deaths();
            garbage();
            restart();
            idle();
            println!("audio: {:?}", statistics().unwrap());
        }
    }
    0
}

fn tones() {
    mark(1);
    let mut s = Stream::open(48_000, 2).unwrap();
    play(&mut s, &mut Tone::new(48_000, &[440, 1000], 10_000.0), 1500, 48_000);
    s.finish().unwrap();
    assert_eq!(s.position(), Ok(72_000));
    println!("ok  tones");
}

fn together() {
    mark(2);
    // And others that leave the driver little time
    let children = ["tone 440", "busy", "busy", "busy"].map(|args| spawn("/bin/audio", args).unwrap());
    let mut s = Stream::open(48_000, 1).unwrap();
    play(&mut s, &mut Tone::new(48_000, &[1000], 8000.0), 800, 48_000);
    s.finish().unwrap();
    for child in children {
        kill(child).unwrap();
        wait(child).unwrap();
    }
    println!("ok  two programs");
}

fn volumes() {
    mark(3);
    let mut s = Stream::open(48_000, 1).unwrap();
    let mut tone = Tone::new(48_000, &[440], 16_000.0);
    play(&mut s, &mut tone, 300, 48_000);
    // (of the stream, of the system, muted); 300 ms each
    let states = [(100, 100, false), (50, 100, false), (100, 50, false), (100, 50, true), (100, 100, false)];
    for (n, (volume, system, muted)) in states.into_iter().enumerate() {
        s.set_volume(volume).unwrap();
        set_system_volume(system).unwrap();
        assert_eq!(set_system_muted(muted), Ok((system, muted)));
        play(&mut s, &mut tone, 300, 48_000);
        while s.position().unwrap() < (n as u64 + 1) * 14_400 {
            sleep_ms(4);
        }
    }
    s.finish().unwrap();
    assert_eq!(system_volume(), Ok((100, false)));
    println!("ok  volumes");
}

fn rates() {
    for (n, rate) in [44_100, 22_050, 96_000].into_iter().enumerate() {
        mark(4 + n as i16);
        let mut s = Stream::open(rate, 1).unwrap();
        play(&mut s, &mut Tone::new(rate as usize, &[1000], 10_000.0), 500, rate as usize);
        s.finish().unwrap();
        assert_eq!(s.position(), Ok(rate as u64 / 2));
    }
    assert_eq!(Stream::open(7999, 1).err(), Some(Errno::Invalid));
    assert_eq!(Stream::open(44_101, 1).err(), Some(Errno::Invalid));
    println!("ok  rates");
}

fn pauses() {
    mark(7);
    let mut s = Stream::open(48_000, 1).unwrap();
    play(&mut s, &mut Tone::new(48_000, &[440], 10_000.0), 600, 48_000);
    while s.position().unwrap() < 9600 {
        sleep_ms(5);
    }
    s.set_paused(true).unwrap();
    sleep_ms(150); // until what is already mixed has been heard
    let at = s.position().unwrap();
    assert!((9600..18_000).contains(&at), "paused at {at}");
    sleep_ms(100);
    assert_eq!(s.position(), Ok(at));
    s.set_paused(false).unwrap();
    s.finish().unwrap();
    assert_eq!(s.position(), Ok(28_800));

    // Elsewhere in the same piece
    mark(8);
    let mut tone = Tone::new(48_000, &[440], 10_000.0);
    play(&mut s, &mut tone, 900, 48_000);
    sleep_ms(200);
    s.restart_at(1_000_000).unwrap();
    assert_eq!(s.position(), Ok(1_000_000));
    play(&mut s, &mut Tone::new(48_000, &[1000], 10_000.0), 300, 48_000);
    s.finish().unwrap();
    assert_eq!(s.position(), Ok(1_014_400));
    println!("ok  pause and position");
}

fn deaths() {
    mark(9);
    let child = spawn("/bin/audio", "tone 440").unwrap();
    let mut s = Stream::open(48_000, 1).unwrap();
    let mut tone = Tone::new(48_000, &[1000], 8000.0);
    play(&mut s, &mut tone, 900, 48_000);
    while s.position().unwrap() < 14_400 {
        sleep_ms(5);
    }
    kill(child).unwrap();
    wait(child).unwrap();
    s.finish().unwrap();
    println!("ok  a program is killed");
}

fn garbage() {
    mark(10);
    let mut s = Stream::open(48_000, 1).unwrap();
    let mut tone = Tone::new(48_000, &[1000], 8000.0);
    play(&mut s, &mut tone, 900, 48_000);

    // More than fits
    let mut full = Stream::open(48_000, 2).unwrap();
    full.set_volume(0).unwrap();
    let mut taken = 0;
    while let n @ 1.. = full.try_write(&[1; 20_000]).unwrap() {
        taken += n;
    }
    assert!((2 * QUEUE..4 * QUEUE).contains(&taken), "{taken} samples");
    let mut wake = [PollItem { fd: full.wake_fd().unwrap(), ready: 0 }];
    while poll(&mut wake, 0) == Ok(1) {
        read(wake[0].fd, &mut [0; 64]).unwrap();
    }
    assert_eq!(poll(&mut wake, 2000), Ok(1), "nobody tells about new room");
    assert!(full.try_write(&[1; 20_000]).unwrap() > 0);

    let server = (0..8).find_map(|n| {
        let server = connect(&format!("dev:audio{n}")).ok()?;
        (send(server, STATISTICS, [0; 3], NO_HANDLE, 0) == 0).then_some(server)
    });
    let server = server.unwrap();
    let (reader, writer) = pipe().unwrap();
    let file = open("/bin/audio", O_READ).unwrap();
    let invalid = Errno::Invalid as u32;
    for (op, args, handle, len) in [
        (OPEN, [48_000, 1, 0], NO_HANDLE, 0),
        (OPEN, [48_000, 1, 0], reader, 0),
        (OPEN, [48_000, 1, 0], file, 0),
        (OPEN, [0, 1, 0], writer, 0),
        (OPEN, [u64::MAX, 1, 0], writer, 0),
        (OPEN, [48_000, 0, 0], writer, 0),
        (OPEN, [48_000, 3, 0], writer, 0),
        (OPEN, [48_000, 1, u64::MAX], writer, 0),
        (WRITE, [u64::MAX; 3], NO_HANDLE, 100),
        (WRITE, [1; 3], writer, MAX_MESSAGE), // not ours any more
        (CONTROL, [0; 3], file, 1),
        (DISCARD, [0, u64::MAX, 0], NO_HANDLE, 0),
        (0, [u64::MAX; 3], file, MAX_MESSAGE),
        (u32::MAX, [u64::MAX; 3], NO_HANDLE, 3),
    ] {
        assert_eq!(send(server, op, args, handle, len), invalid, "request {op} {args:?}");
    }
    let mut more = Vec::new();
    let error = loop {
        match Stream::open(8000, 1) {
            Ok(s) => more.push(s),
            Err(e) => break e,
        }
    };
    assert_eq!((error, more.len()), (Errno::Quota, 6));
    more[0].restart_at(u64::MAX).unwrap();
    more[0].write(&[0; 100]).unwrap();
    // Half a frame
    let mut raw = [0; 3];
    let mut m = message(WRITE, [0; 3], &mut raw, 3);
    for id in 1..100 {
        (m.op, m.len, m.args) = (WRITE, 3, [id, 0, 0]);
        call(server, &mut m, 2000).unwrap();
        assert_eq!(m.op, invalid);
    }
    drop(more);
    [server, reader, writer, file].into_iter().for_each(|fd| close(fd).unwrap());
    s.finish().unwrap();
    println!("ok  too much and garbage");
}
fn send(server: u64, op: u32, args: [u64; 3], handle: u64, len: usize) -> u32 {
    let mut data = vec![0x55; MAX_MESSAGE];
    let mut m = message(op, args, &mut data, len);
    m.handles[0] = handle;
    call(server, &mut m, 2000).unwrap();
    m.op
}

fn restart() {
    set_system_volume(50).unwrap();
    mark(0); // at another volume, so nothing that is searched for
    let mut s = Stream::open(48_000, 1).unwrap();
    s.set_volume(99).unwrap();
    let mut tone = Tone::new(48_000, &[1000], 32_000.0);
    play(&mut s, &mut tone, 400, 48_000);
    sleep_ms(300);
    let old = driver();
    kill(old[2]).unwrap();
    let start = uptime_ms();
    play(&mut s, &mut tone, 400, 48_000);
    // Everything before was played or lost, so this is of the new instance.
    while s.position().unwrap() <= 19_200 {
        assert!(uptime_ms() - start < 4000, "the sound does not come back");
        sleep_ms(4);
    }
    let gap = uptime_ms() - start;
    s.finish().unwrap();
    assert_eq!(driver()[0], old[0] + 1);
    assert_eq!(system_volume(), Ok((50, false)));
    set_system_volume(100).unwrap();
    println!("ok  the driver is killed: back after {gap} ms");
}

fn idle() {
    // How long a sound takes: first with the card at rest
    let mut s = Stream::open(48_000, 1).unwrap();
    let latency = |s: &mut Stream| {
        let before = s.position().unwrap();
        let start = uptime_ms();
        s.write(&[0; 960]).unwrap();
        while s.position().unwrap() == before {
            sleep_ms(1);
        }
        let ms = uptime_ms() - start;
        s.finish().unwrap();
        ms
    };
    sleep_ms(1000);
    let before = driver();
    sleep_ms(1000);
    assert_eq!(driver(), before, "interrupts although nothing plays");
    let at_rest = latency(&mut s);
    let others = latency(&mut s);
    println!("ok  idle; a sound takes {at_rest} ms, and {others} ms while the card runs");
}

/// Not a test: what playing costs
fn load() {
    let cycles = || -> Vec<(String, u64)> {
        let tasks = read_text("/sys/tasks").unwrap();
        let fields = tasks.lines().skip(1).map(|l| l.split_whitespace().collect::<Vec<_>>());
        fields.map(|f| (format!("{} {}", f[0], f[6]), f[3].parse().unwrap())).collect()
    };
    for rate in [48_000, 44_100] {
        let mut s = Stream::open(rate as u32, 2).unwrap();
        let mut tone = Tone::new(rate, &[440, 1000], 10_000.0);
        play(&mut s, &mut tone, 1000, rate);
        let (before, late) = (cycles(), statistics().unwrap());
        play(&mut s, &mut tone, 10_000, rate);
        let after = cycles();
        let used = |name: &String, c: u64| c - before.iter().find(|b| b.0 == *name).map_or(0, |b| b.1);
        let all: u64 = after.iter().map(|(name, c)| used(name, *c)).sum();
        for (name, c) in &after {
            if name.ends_with(" audio") {
                println!("{rate} Hz: {name} {}/1000 of the CPU", used(name, *c) * 1000 / all);
            }
        }
        println!("late before {late:?} and after {:?}", statistics().unwrap());
    }
}
