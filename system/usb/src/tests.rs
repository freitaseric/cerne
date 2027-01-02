use crate::descriptor::{control_packet, interfaces, Endpoint};
use crate::input::{Input, Keyboard, Mouse};
use crate::layout::{interval, Place, Ring, Trb, RING};
use crate::report::{Layout, Motion};
use crate::*;
use abi::InputEvent;
use alloc::{vec, vec::Vec};

/// A composite device: a boot keyboard, and a mouse with a second setting
#[rustfmt::skip]
const CONFIGURATION: [u8; 75] = [
    9, 2, 75, 0, 2, 1, 0, 0xA0, 50,
    9, 4, 0, 0, 1, 3, 1, 1, 0,
    9, 0x21, 0x11, 1, 0, 1, 0x22, 65, 0,
    7, 5, 0x81, 3, 8, 0, 10,
    9, 4, 1, 0, 1, 3, 1, 2, 0,
    9, 0x21, 0x11, 1, 0, 1, 0x22, 0x2C, 1,
    7, 5, 0x82, 3, 0x40, 0, 1,
    9, 4, 1, 1, 1, 3, 1, 2, 0,
    7, 5, 0x83, 3, 8, 0, 1,
];

/// A report with an id, buttons, padding, 12 bits for each axis, and a wheel,
/// after one for volume keys. The usages come before their page.
#[rustfmt::skip]
const MOUSE: [u8; 80] = [
    0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01, 0x85, 0x01, 0x19, 0x00, 0x2A, 0x3C, 0x02, 0x75, 0x10, 0x95, 0x02, 0x81, 0x00, 0xC0,
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xA1, 0x00,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x75, 0x01, 0x95, 0x05, 0x81, 0x02, 0x75, 0x03, 0x95, 0x01, 0x81, 0x01,
    0x09, 0x30, 0x09, 0x31, 0x05, 0x01, 0x16, 0x01, 0xF8, 0x26, 0xFF, 0x07, 0x75, 0x0C, 0x95, 0x02, 0x81, 0x06,
    0x09, 0x38, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, 0xC0, 0xC0, 0x00, 0x00,
];

#[test]
fn configuration() {
    let all = interfaces(&CONFIGURATION);
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].class, all[0].subclass, all[0].protocol, all[0].report_len), (3, 1, 1, 65));
    assert_eq!((all[1].number, all[1].protocol, all[1].report_len), (1, 2, 300));
    assert_eq!(all[1].endpoints.len(), 1, "other settings are left out");
    let e = all[1].interrupt_in().unwrap();
    assert_eq!(e, Endpoint { address: 0x82, attributes: 3, packet: 64, interval: 1 });
    assert_eq!(e.id(), 5);
    // Endpoints that cannot be right
    for (at, v) in [(29, 0x80), (29, 0x01), (30, 2), (31, 0)] {
        let mut d = CONFIGURATION;
        d[at] = v;
        assert!(interfaces(&d)[0].interrupt_in().is_none());
    }
    assert_eq!(control_packet(FULL, 32), Some(32));
    assert_eq!(control_packet(SUPER + 1, 9), Some(512));
    assert_eq!(control_packet(LOW, 64), None);
    assert_eq!(control_packet(HIGH, 0), None);
}

#[test]
fn report_descriptor() {
    let l = Layout::parse(&MOUSE).unwrap();
    assert!(l.has_wheel());
    let report = [2, 0b101, 0xFE, 0x5F, 0x00, 0xFF];
    assert_eq!(l.len(&report), 6);
    assert_eq!(l.read(&report), Some(Motion { x: -2, y: 5, wheel: -1, buttons: 0b101 }));
    assert_eq!(l.read(&report[..4]), Some(Motion { x: -2, y: 0, wheel: 0, buttons: 0b101 }), "too short");
    assert_eq!(l.read(&[1, 1, 0, 0, 0, 0]), None, "another report");

    // QEMU's mouse, whose second byte is X
    let boot = Layout::BOOT.read(&[2, 10, 0xF6]).unwrap();
    assert_eq!(boot, Motion { x: 10, y: -10, wheel: 0, buttons: 2 });
    // A tablet reports positions, a joystick is no mouse.
    let mut tablet = MOUSE;
    tablet[67] = 2;
    assert!(Layout::parse(&tablet).is_none());
    let mut joystick = MOUSE;
    joystick[23] = 4;
    assert!(Layout::parse(&joystick).is_none());
}

/// Whatever a device says, nothing may go wrong but its own work.
#[test]
fn nonsense() {
    let mut state = 1u32;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as usize
    };
    let mut understood = 0;
    for _ in 0..200_000 {
        let (mut a, mut b) = (CONFIGURATION, MOUSE);
        for _ in 0..1 + random() % 4 {
            a[random() % CONFIGURATION.len()] = random() as u8;
            b[random() % MOUSE.len()] = random() as u8;
        }
        for i in interfaces(&a[..random() % (a.len() + 1)]) {
            assert!(i.interrupt_in().is_none_or(|e| (2..32).contains(&e.id()) && e.packet <= 1024));
        }
        if let Some(l) = Layout::parse(&b) {
            understood += 1;
            let report: Vec<u8> = (0..random() % 12).map(|_| random() as u8).collect();
            let (mut input, mut mouse) = (Input::new(), Mouse::new(l));
            assert!(l.len(&report) <= 8192);
            input.mouse(&mut mouse, &report);
            input.remove_mouse(mouse);
            assert_eq!(input.events.last().unwrap().state, 0);
        }
    }
    assert!(understood > 1000);
    // Sizes and counts as large as they can be, and more pops than pushes
    for size in [&[0x77, 0xFF, 0xFF, 0xFF, 0xFF][..], &[0x75, 0]] {
        let count = [0x97, 0xFF, 0xFF, 0xFF, 0xFF, 0x1B, 0, 0, 0, 0, 0x2B, 0xFF, 0xFF, 0xFF, 0xFF, 0x81, 6];
        let d = [&[5, 1, 9, 2, 0xA1, 1][..], size, &count, &count].concat();
        assert!(Layout::parse(&d).is_none());
    }
    assert!(Layout::parse(&[0xB4]).is_none());
    assert!(Layout::parse(&[0xFE]).is_none());
    assert!(Layout::parse(&[0xFE, 200, 1]).is_none());
}

/// New events, as (code, pressed)
fn keys(input: &mut Input) -> Vec<(i16, u8)> {
    input.events.drain(..).filter(|e| e.kind == InputEvent::KEY).map(|e| (e.x, e.state)).collect()
}

#[test]
fn keyboard() {
    let mut input = Input::new();
    let released = keys(&mut input);
    assert!(released.contains(&(0x2A, 0)) && released.contains(&(0xC8, 0)) && released.iter().all(|k| k.1 == 0));

    let (mut a, mut b) = (Keyboard::default(), Keyboard::default());
    // Shift and A together, then B while A is held
    input.keyboard(&mut a, &[2, 0, 4, 0, 0, 0, 0, 0], 0);
    assert_eq!(keys(&mut input), [(0x2A, 1), (0x1E, 1)]);
    input.keyboard(&mut a, &[0, 0, 4, 5, 0, 0, 0, 0], 0);
    assert_eq!(keys(&mut input), [(0x2A, 0), (0x30, 1)]);
    // Too many keys: only the modifiers are known
    input.keyboard(&mut a, &[1, 0, 1, 1, 1, 1, 1, 1], 0);
    assert_eq!(keys(&mut input), [(0x1D, 1)]);
    // A second keyboard holds B, too. Twice the same key counts once.
    input.keyboard(&mut b, &[0, 0, 5, 5, 0xFF, 0x67], 0);
    assert_eq!(keys(&mut input), [(0x59, 1)]);
    input.remove_keyboard(a);
    assert_eq!(keys(&mut input), [(0x1D, 0), (0x1E, 0)]);
    input.keyboard(&mut b, &[], 0);
    assert_eq!(keys(&mut input), [(0x30, 0), (0x59, 0)]);

    // Arrow up, the key next to the right shift, keypad Enter, F12, right Alt
    input.keyboard(&mut b, &[0x40, 0, 0x52, 0x87, 0x58, 0x45, 0x88, 0x27], 0);
    assert_eq!(keys(&mut input), [(0xB8, 1), (0xC8, 1), (0x73, 1), (0x9C, 1), (0x58, 1), (0x0B, 1)]);
}

#[test]
fn repeat() {
    let (mut input, mut k) = (Input::new(), Keyboard::default());
    input.keyboard(&mut k, &[0, 0, 4], 1000);
    keys(&mut input);
    assert_eq!(input.due(), Some(1500));
    input.tick(1499);
    assert_eq!(keys(&mut input), []);
    input.tick(1501);
    assert_eq!((keys(&mut input), input.due()), (vec![(0x1E, 1)], Some(1592)));
    input.tick(5000);
    assert_eq!((keys(&mut input), input.due()), (vec![(0x1E, 1)], Some(5001)), "late");
    // The last key repeats. Releasing another one changes nothing.
    input.keyboard(&mut k, &[0, 0, 4, 5], 6000);
    input.keyboard(&mut k, &[0, 0, 5], 6010);
    assert_eq!(input.due(), Some(6500));
    input.remove_keyboard(k);
    assert_eq!(input.due(), None);
}

#[test]
fn mice() {
    let mut input = Input::new();
    input.events.clear();
    let (mut a, mut b) = (Mouse::new(Layout::parse(&MOUSE).unwrap()), Mouse::new(Layout::BOOT));
    let events = |input: &mut Input| -> Vec<_> { input.events.drain(..).map(|e| (e.state, e.x, e.y, e.wheel)).collect() };
    input.mouse(&mut a, &[2, 1, 0, 0, 0, 1]);
    assert_eq!(events(&mut input), [(1, 0, 0, -1)], "up is negative");
    input.mouse(&mut a, &[2, 1, 0, 0, 0, 0]);
    assert_eq!(events(&mut input), [], "nothing new");
    input.mouse(&mut b, &[3, 5, 0]);
    input.remove_mouse(a);
    assert_eq!(events(&mut input), [(3, 5, 0, 0)], "the other one still holds the button");
    input.remove_mouse(b);
    assert_eq!(events(&mut input), [(0, 0, 0, 0)]);
}

#[test]
fn ring() {
    let mut memory = vec![[0u32; 4]; RING + 1];
    let mut ring = Ring::new(16);
    let start = 0x1_0000_2000;
    // Read along like the controller does.
    let (mut at, mut cycle) = (1, 1);
    for n in 0..100 {
        assert_eq!(ring.position(start), start + 16 * (at as u64 - 1) | cycle as u64);
        let offset = ring.push([n, 0, 0, 1 << 10 | 1], start, |offset, trb: Trb| memory[offset / 16] = trb);
        assert_eq!(offset, at * 16);
        assert_eq!(memory[at], [n, 0, 0, 1 << 10 | cycle]);
        at += 1;
        if at == RING {
            assert_eq!(memory[at], [0x2000, 1, 0, 6 << 10 | 2 | cycle]);
            (at, cycle) = (1, cycle ^ 1);
        }
        assert_ne!(memory[at][3] & 1, cycle, "the ring ends here");
    }
}

#[test]
fn places() {
    // Port 3: a high-speed hub, in its port 2 a full-speed one, there a mouse
    let root = Place::root(3, HIGH);
    assert_eq!(root.context(3, Some((4, 1))), [3 << 20 | 1 << 26 | 3 << 27, 3 << 16 | 4 << 24, 1 << 16]);
    let hub = root.behind(7, 2, FULL).unwrap();
    assert_eq!(hub.context(1, None), [2 | 1 << 20 | 1 << 27, 3 << 16, 7 | 2 << 8]);
    let mouse = hub.behind(8, 1, LOW).unwrap();
    assert_eq!(mouse.context(3, None), [0x12 | 2 << 20 | 3 << 27, 3 << 16, 7 | 2 << 8], "the translator is the first hub");
    // No translator at high speed, or without a high-speed hub
    assert_eq!(root.behind(7, 2, HIGH).unwrap().context(1, None)[2], 0);
    assert_eq!(Place::root(1, FULL).behind(7, 2, LOW).unwrap().context(1, None)[2], 0);
    // The route has room for 5 hubs, and 15 ports each.
    let deep = (0..5).try_fold(root, |p, _| p.behind(1, 200, HIGH)).unwrap();
    assert_eq!(deep.context(1, None)[0] & 0xF_FFFF, 0xF_FFFF);
    assert!(deep.behind(1, 1, HIGH).is_none());

    assert_eq!([0, 1, 10, 255].map(|n| interval(LOW, n)), [3, 3, 6, 10]);
    assert_eq!([0, 1, 7, 255].map(|n| interval(HIGH, n)), [0, 0, 6, 15]);
}
