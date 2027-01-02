extern crate std;
use crate::{codec::*, mix::*, resample::*, Frame};
use abi::audio::{MAX_POSITION, QUEUE};
use std::{collections::BTreeMap, vec, vec::Vec};

fn bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}
fn stream(id: u64, rate: u64, channels: u64) -> Stream {
    Stream::new(id, 1, 5, [rate, channels, 0], 48_000).unwrap()
}
fn mix(m: &mut Mixer, time: &mut u64, frames: usize) -> Vec<Frame> {
    let mut out = vec![[0; 2]; frames];
    for part in out.chunks_mut(256) {
        m.mix(*time, part);
        *time += part.len() as u64;
    }
    out
}

/// How loud a tone comes out of the conversion, and how loud everything else is,
/// compared to the tone that went in
fn convert(from: u64, to: u64, hz: f64) -> (f64, f64) {
    let mut r = Resampler::new(from, to).unwrap();
    let wave = |rate: u64, n: usize| (2.0 * std::f64::consts::PI * hz * n as f64 / rate as f64).sin();
    let count = to as usize / 5;
    let input: Vec<Frame> = (0..r.window(count)).map(|n| [(wave(from, n) * 16_000.0).round() as i16, -7000]).collect();
    let (mut at, mut out) = (0, Vec::new());
    for _ in 0..count {
        let (frame, on) = r.next(&input[at..]);
        assert_eq!(frame[1], -7000, "a level that does not change");
        out.push(frame[0] as f64);
        at += on;
    }
    let w = 2.0 * std::f64::consts::PI * hz / to as f64;
    let sum = |f: &dyn Fn(f64) -> f64| out.iter().enumerate().map(|(n, s)| s * f(w * n as f64)).sum::<f64>() * 2.0 / count as f64;
    let (a, b) = (sum(&f64::sin), sum(&f64::cos));
    let rest = out.iter().enumerate().map(|(n, s)| s - a * (w * n as f64).sin() - b * (w * n as f64).cos());
    let rest = (rest.map(|d| d * d).sum::<f64>() * 2.0 / count as f64).sqrt();
    let db = |v: f64| 20.0 * (v / 16_000.0).log10();
    (db(a.hypot(b)), db(rest))
}

#[test]
fn rates() {
    for from in [8000, 11_025, 16_000, 22_050, 32_000, 44_100, 88_200, 96_000, 176_400, 192_000] {
        for hz in [100.0, 1000.0, 3000.0, 15_000.0] {
            if hz < from as f64 * 0.38 {
                let (level, rest) = convert(from, 48_000, hz);
                assert!(level.abs() < 0.05 && rest < -68.0, "{from}, {hz} Hz: {level} dB, {rest} dB");
            }
        }
    }
    // What 48 kHz cannot contain must not come back as another tone.
    let (_, rest) = convert(96_000, 48_000, 31_000.0);
    assert!(rest < -68.0, "{rest} dB");
    // For cards without 48 kHz
    let (level, rest) = convert(48_000, 44_100, 1000.0);
    assert!(level.abs() < 0.05 && rest < -68.0);
    for bad in [0, 7999, 192_001, u64::MAX, 44_101] {
        assert!(Resampler::new(bad, 48_000).is_none(), "{bad}");
    }
}

#[test]
fn adding_up() {
    let (mut m, mut time) = (Mixer::new(100, false), 0);
    let (mut a, mut b) = (stream(1, 48_000, 2), stream(2, 48_000, 1));
    assert_eq!(a.write(&bytes(&[30_000, -30_000].repeat(2000))), Some(2000));
    assert_eq!(b.write(&bytes(&[10_000; 2000])), Some(2000));
    m.streams = vec![a, b];
    let out = mix(&mut m, &mut time, 3000);
    assert_eq!(out[1000], [32_767, -20_000], "no wraparound");
    assert!(out[2000..].iter().all(|f| *f == [0; 2]));
    assert!(out.windows(2).all(|w| w[0][1].abs_diff(w[1][1]) < 130), "a click");
    assert!(m.streams.iter().all(|s| s.news && s.queued() == 0));
    assert!(!m.is_active());
}

#[test]
fn a_full_queue_and_half_frames() {
    let mut s = stream(1, 48_000, 2);
    assert_eq!(s.write(&[0; 6]), None);
    assert_eq!(s.write(&vec![1; 4 * QUEUE + 400]), Some(QUEUE));
    assert_eq!(s.write(&[0; 4]), Some(0));
    assert_eq!(s.write(&[]), Some(0));
    let (mut m, mut time) = (Mixer::new(100, false), 0);
    m.streams.push(s);
    mix(&mut m, &mut time, QUEUE / 4 - 256);
    assert!(!m.streams[0].news);
    mix(&mut m, &mut time, 256);
    assert!(m.streams[0].news, "there is room again");
}

#[test]
fn positions() {
    for rate in [48_000, 44_100] {
        let (mut m, mut time) = (Mixer::new(100, false), 0);
        let mut s = stream(1, rate, 1);
        s.write(&bytes(&[9000; 20_000]));
        m.streams.push(s);
        mix(&mut m, &mut time, 4096);
        // None of it has been heard, then half, then all.
        let heard = 4096 * rate / 48_000;
        let at = |m: &Mixer, now| m.streams[0].position(now);
        assert!(at(&m, 0) <= 1);
        assert!(at(&m, 2048).abs_diff(heard / 2) <= 1);
        assert_eq!(at(&m, 4096), at(&m, 9999));
        assert!(at(&m, 4096).abs_diff(heard) <= 1);

        m.streams[0].control(100, true);
        mix(&mut m, &mut time, 4096);
        let paused = at(&m, time);
        assert!(paused.abs_diff(heard + FADE as u64 * rate / 48_000) <= 1);
        assert_eq!(mix(&mut m, &mut time, 1000), vec![[0; 2]; 1000]);
        assert_eq!(at(&m, time), paused);
        assert!(!m.is_active());

        m.streams[0].control(100, false);
        mix(&mut m, &mut time, 1024);
        m.streams[0].discard(777);
        assert_eq!(at(&m, time - 1024), 777);
        assert_eq!(m.streams[0].write(&bytes(&[-9000; 5000])), Some(5000));
        let out = mix(&mut m, &mut time, 9000);
        assert!(out.windows(2).all(|w| w[0][0].abs_diff(w[1][0]) < 60), "a click");
        assert!(out.iter().any(|f| f[0] == -9000));
        assert_eq!(at(&m, time), 777 + 5000);
        m.streams[0].discard(u64::MAX);
        assert_eq!(at(&m, time), MAX_POSITION);
    }
}

#[test]
fn closing_fades_out() {
    let (mut m, mut time) = (Mixer::new(100, false), 0);
    let mut s = stream(1, 48_000, 1);
    s.write(&bytes(&[9000; 20_000]));
    m.streams.push(s);
    mix(&mut m, &mut time, 1024);
    m.streams[0].pipe = None;
    let out = mix(&mut m, &mut time, 1024);
    assert!(out.windows(2).all(|w| w[0][0].abs_diff(w[1][0]) < 60) && out[1000] == [0; 2]);
    assert!(m.streams.is_empty());
}

/// A codec that is a table
#[derive(Default)]
struct Fake {
    /// Widgets from node 2 on: (capabilities, inputs, capabilities and
    /// configuration of a pin)
    widgets: Vec<(u32, Vec<u32>, u32, u32)>,
    plugged: Vec<u32>,
    /// What was set last, by node and command, and for amplifiers by which one
    set: BTreeMap<(u32, u32), u32>,
}
impl Link for Fake {
    fn rest(&mut self) {}
    fn ask(&mut self, node: u32, command: u32) -> u32 {
        let (verb, payload) = (command >> 8, command & 0xFF);
        let widget = node.checked_sub(2).and_then(|n| self.widgets.get(n as usize));
        match (verb, payload) {
            (0xF00, 4) if node == 0 => 1 << 16 | 1,
            (0xF00, 4) if node == 1 => 2 << 16 | self.widgets.len() as u32,
            (0xF00, 5) if node == 1 => 1,
            (0xF00, 9) => widget.unwrap().0,
            (0xF00, 0x0A) => 0x000E_0060, // 44.1 and 48 kHz; 16, 20 and 24 bits
            (0xF00, 0x0C) => widget.unwrap().2,
            (0xF00, 0x0D | 0x12) => 0x8003_1F17, // 0 dB is step 0x17 of 0x1F
            (0xF00, 0x0E) => widget.unwrap().1.len() as u32,
            (0xF02, _) => widget.unwrap().1[payload as usize..].iter().take(4).rev().fold(0, |a, i| a << 8 | i),
            (0xF1C, _) => widget.unwrap().3,
            (0xF09, _) => (self.plugged.contains(&node) as u32) << 31,
            (0x300..=0x3FF, _) => {
                self.set.insert((node, verb & 0x3CF), payload);
                0
            }
            (0x200..=0x2FF, _) => {
                self.set.insert((node, 0x200), command & 0xFFFF);
                0
            }
            _ => {
                self.set.insert((node, verb), payload);
                0
            }
        }
    }
}
impl Fake {
    /// Follow what was set from a pin to the DAC.
    fn hears(&self, pin: u32) -> bool {
        let set = |node, verb| self.set.get(&(node, verb)).copied().unwrap_or(0);
        let mut node = pin;
        if set(pin, 0x707) & 0x40 == 0 {
            return false;
        }
        loop {
            let (caps, inputs, ..) = &self.widgets[node as usize - 2];
            assert!(caps & 1 << 10 == 0 || self.set.get(&(node, 0x705)) == Some(&0), "{node} has no power");
            assert!(caps & 4 == 0 || set(node, 0x380) == 0x17, "{node} is silent");
            let kind = caps >> 20;
            if kind == 0 {
                return set(node, 0x706) == STREAM << 4 && set(node, 0x200) == 0x0011;
            }
            let open = |i: &usize| caps & 2 == 0 || set(node, 0x340 | *i as u32) == 0x17;
            let input = if kind == 2 {
                let all: Vec<_> = (0..inputs.len()).filter(open).collect();
                assert_eq!(all.len(), 1, "a mixer with sound from elsewhere");
                all[0]
            } else {
                set(node, 0x701) as usize
            };
            node = inputs[input];
        }
    }
}

const DAC: u32 = 0x0000_0405;
const MIXER: u32 = 0x0020_0103;
const PIN: u32 = 0x0040_0585;
const DIGITAL: u32 = 1 << 9;
const SPEAKER: u32 = 0x9017_0110;
const HEADPHONES: u32 = 0x0221_1020;
const LINE: u32 = 0x0101_4010;
const NOTHING: u32 = 0x4111_11F0;

/// Arranged like those of laptops: each pin can choose between two mixers, and
/// each of these also gets sound from the microphone.
fn laptop() -> Fake {
    let pin = |inputs: &[u32], caps, configuration| (PIN, inputs.to_vec(), caps, configuration);
    let widgets = vec![
        (DAC, vec![], 0, 0),                         // 2
        (DAC, vec![], 0, 0),                         // 3
        (DAC | DIGITAL, vec![], 0, 0),               // 4
        (MIXER, vec![9, 2], 0, 0),                   // 5
        (MIXER, vec![9, 3], 0, 0),                   // 6
        pin(&[5, 6], 0x0001_0010, SPEAKER),          // 7
        pin(&[6, 5], 0x0000_001C, HEADPHONES),       // 8
        (PIN & !0x100, vec![], 0x20, 0x90A7_0130),   // 9: microphone
        pin(&[5, 6], 0x0000_0010, NOTHING),          // 10
        (PIN | DIGITAL, vec![4], 0x10, 0x0145_1140), // 11: S/PDIF
    ];
    Fake { widgets, ..Fake::default() }
}

#[test]
fn a_laptop() {
    let mut f = laptop();
    let codec = Codec::new(&mut f).unwrap();
    assert_eq!(codec.format, Format { rate: 48_000, wide: false, code: 0x0011 });
    assert!(!f.hears(7), "before it is asked to play");
    codec.route(&mut f);
    assert!(f.hears(7) && !f.hears(8));
    assert_eq!(f.set[&(7, 0x70C)], 2);
    assert_eq!(f.set[&(8, 0x708)] & 0x80, 0x80, "the codec reports plugs");
    f.plugged.push(8);
    codec.route(&mut f);
    assert!(f.hears(8) && !f.hears(7));
    assert_eq!(f.set[&(8, 0x707)], 0xC0);
    f.plugged.clear();
    codec.route(&mut f);
    assert!(f.hears(7) && !f.hears(8));
    assert!(!f.set.contains_key(&(10, 0x707)) && !f.set.contains_key(&(11, 0x707)));
}

#[test]
fn codecs_without_sound() {
    // Only digital, such as HDMI; nothing connected; loops; inputs that do not
    // exist; one that does not answer
    let hdmi = vec![(DAC | DIGITAL, vec![], 0, 0), (PIN | DIGITAL, vec![2], 0x94, 0x1856_0010)];
    let unconnected = vec![(DAC, vec![], 0, 0), (PIN, vec![2], 0x10, NOTHING)];
    let circle = vec![(MIXER, vec![3, 2], 0, 0), (MIXER, vec![2], 0, 0), (PIN, vec![2, 3, 4], 0x10, LINE)];
    let nowhere = vec![(DAC, vec![], 0, 0), (PIN, vec![0, 1, 99, 0x7F], 0x10, LINE)];
    for widgets in [hdmi, unconnected, circle, nowhere, vec![]] {
        assert!(Codec::new(&mut Fake { widgets, ..Fake::default() }).is_none());
    }
    struct Says(u32);
    impl Link for Says {
        fn ask(&mut self, _: u32, _: u32) -> u32 {
            self.0
        }
        fn rest(&mut self) {}
    }
    for answer in [0, !0, 0x0101_0101, 0x8080_8080] {
        if let Some(codec) = Codec::new(&mut Says(answer)) {
            codec.route(&mut Says(answer));
        }
    }
}

#[test]
fn outputs_and_formats() {
    // (headphones, can detect, plugged)
    let (speaker, line, unplugged) = ((false, false, false), (false, true, false), (true, true, false));
    assert_eq!(choose(&[speaker, line, unplugged]), [true, true, false]);
    assert_eq!(choose(&[speaker, (true, true, true), unplugged]), [false, true, false]);
    assert_eq!(choose(&[unplugged]), [true], "perhaps the codec is wrong");
    assert_eq!(choose(&[speaker, (true, false, false)]), [true, true]);

    assert_eq!(format(1 << 17 | 1 << 5), Format { rate: 44_100, wide: false, code: 0x4011 });
    assert_eq!(format(1 << 19 | 1 << 8), Format { rate: 96_000, wide: true, code: 0x0831 });
    assert_eq!(format(0), Format { rate: 48_000, wide: false, code: 0x0011 });
}
