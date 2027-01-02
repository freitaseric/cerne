use super::*;
use alloc::{vec, vec::Vec};
extern crate std;

const ROOT: usize = 0x20;
const RSDT: usize = 0x100;
const XSDT: usize = 0x200;
const FADT: usize = 0x300;
const DSDT: usize = 0x500;
const SSDT: usize = 0x600;
/// As QEMU has it, but with other values
const S5: &[u8] = b"\x08_S5_\x12\x07\x04\x0A\x05\x0A\x06\0";

/// Correct the checksum at `at` of the first `len` bytes.
fn seal(b: &mut [u8], at: usize, len: usize) {
    b[at] = 0;
    b[at] = b[..len].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
}
fn put_table(m: &mut [u8], at: usize, signature: &[u8], body: &[u8]) {
    let len = HEADER + body.len();
    let t = &mut m[at..at + len];
    t[..4].copy_from_slice(signature);
    t[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    t[HEADER..].copy_from_slice(body);
    seal(t, 9, len);
}
fn fadt() -> Vec<u8> {
    let mut t = vec![0; 244 - HEADER];
    let mut put = |at: usize, v: &[u8]| t[at - HEADER..][..v.len()].copy_from_slice(v);
    put(40, &(DSDT as u32).to_le_bytes());
    put(48, &0xB2u32.to_le_bytes());
    put(52, &[0xF1]);
    put(64, &0x604u32.to_le_bytes());
    put(112, &(1u32 << 10).to_le_bytes());
    put(116, &[1, 8, 0, 1]);
    put(120, &0xCF9u64.to_le_bytes());
    put(128, &[0x0F]);
    t
}
fn computer() -> Vec<u8> {
    let mut m = vec![0; 0x800];
    m[ROOT..ROOT + 8].copy_from_slice(b"RSD PTR ");
    m[ROOT + 15] = 2;
    m[ROOT + 16..ROOT + 20].copy_from_slice(&(RSDT as u32).to_le_bytes());
    m[ROOT + 20] = 36;
    m[ROOT + 24..ROOT + 32].copy_from_slice(&(XSDT as u64).to_le_bytes());
    seal(&mut m[ROOT..], 8, 20);
    seal(&mut m[ROOT..], 32, 36);
    put_table(&mut m, RSDT, b"RSDT", &[(FADT as u32).to_le_bytes(), (SSDT as u32).to_le_bytes()].concat());
    put_table(&mut m, XSDT, b"XSDT", &[(FADT as u64).to_le_bytes(), (SSDT as u64).to_le_bytes()].concat());
    put_table(&mut m, FADT, b"FACP", &fadt());
    put_table(&mut m, DSDT, b"DSDT", S5);
    put_table(&mut m, SSDT, b"SSDT", b"nothing");
    m
}
fn look(m: &[u8]) -> Result<Power, &'static str> {
    read(ROOT as u64, |at, len| {
        let at = usize::try_from(at).ok()?;
        Some(m.get(at..at.checked_add(len)?)?.to_vec())
    })
}
const GOOD: Power = Power {
    control: [Some(Register::Port(0x604)), None],
    off: Some([5, 6]),
    enable: Some((0xB2, 0xF1)),
    reset: Some((Register::Port(0xCF9), 0x0F)),
};

#[test]
fn good_tables() {
    let mut m = computer();
    assert_eq!(find_root(&m), Some(ROOT));
    assert_eq!(look(&m), Ok(GOOD));
    // Version 1 has only the short list.
    m[ROOT + 15] = 0;
    seal(&mut m[ROOT..], 8, 20);
    assert_eq!(look(&m), Ok(GOOD));
    // The value may be in another table.
    put_table(&mut m, DSDT, b"DSDT", b"_S5_ is not here");
    put_table(&mut m, SSDT, b"SSDT", S5);
    assert_eq!(look(&m), Ok(GOOD));
}

#[test]
fn long_addresses() {
    let mut m = computer();
    let mut t = fadt();
    t[140 - HEADER..][..8].copy_from_slice(&(SSDT as u64).to_le_bytes());
    t[172 - HEADER] = 0;
    t[176 - HEADER..][..8].copy_from_slice(&0xFED0_0004u64.to_le_bytes());
    t[184 - HEADER] = 1;
    t[188 - HEADER..][..8].copy_from_slice(&0x1804u64.to_le_bytes());
    put_table(&mut m, FADT, b"FACP", &t);
    put_table(&mut m, SSDT, b"DSDT", S5);
    put_table(&mut m, DSDT, b"DSDT", b"the old one");
    let control = [Some(Register::Memory(0xFED0_0004)), Some(Register::Port(0x1804))];
    assert_eq!(look(&m), Ok(Power { control, ..GOOD }));
}

#[test]
fn damaged_tables() {
    let damaged = |at: usize| {
        let mut m = computer();
        m[at] ^= 0x10;
        look(&m)
    };
    assert!(damaged(ROOT + 3).is_err() && damaged(ROOT + 9).is_err());
    assert_eq!(damaged(XSDT + 40), Ok(GOOD), "the other list");
    assert_eq!(damaged(ROOT + 33), Ok(GOOD), "the other list");
    assert!(damaged(FADT + 100).is_err());
    assert_eq!(damaged(DSDT + 20), Ok(Power { off: None, ..GOOD }));
    let mut m = computer();
    m[ROOT] = 0;
    assert_eq!(find_root(&m), None);
    assert_eq!(find_root(b"RSD PTR "), None);
}

#[test]
fn bad_registers() {
    let changed = |changes: &[(usize, u8)]| {
        let (mut m, mut t) = (computer(), fadt());
        changes.iter().for_each(|&(at, v)| t[at - HEADER] = v);
        put_table(&mut m, FADT, b"FACP", &t);
        look(&m).unwrap()
    };
    assert_eq!(changed(&[(66, 1)]).control, [None; 2], "a port above 0xFFFF");
    assert_eq!(changed(&[(122, 1)]).reset, None, "a port above 0xFFFF");
    assert_eq!(changed(&[(116, 2)]).reset, None, "an unknown kind");
    assert_eq!(changed(&[(113, 0)]).reset, None, "none is supported");
    assert_eq!(changed(&[(52, 0)]).enable, None);
    assert_eq!(changed(&[(172, 0), (176, 1)]).control, GOOD.control, "an odd address");
    // The shortest possible table
    let mut m = computer();
    put_table(&mut m, FADT, b"FACP", &[]);
    assert_eq!(look(&m), Ok(Power { control: [None; 2], off: None, enable: None, reset: None }));
}

#[test]
fn values_for_off() {
    assert_eq!(find_off(b"\x08\\_S5_\x12\x06\x04\0\0\0\0"), Some([0, 0]));
    assert_eq!(find_off(b"\x08_S5_\x12\x05\x02\x01\x0A\x07"), Some([1, 7]));
    assert_eq!(find_off(b"\x08_S5_\x12\x05\x01\x0B\x05\x06"), Some([5, 6]), "both in one");
    assert_eq!(find_off(b"\x08_S5_\x12\x08\x04\x0C\x05\0\0\0\x01"), Some([5, 1]));
    assert_eq!(find_off(b"\x08_S5_\x12\x46\x00\x04\x07\x07\0"), None, "not a number");
    assert_eq!(find_off(b"\x08_S5_\x12\x46\x00\x04\x0A\x07\x01"), Some([7, 1]), "a long length");
    for bad in [
        &b"_S5_\x12\x05\x02\x01\x0A\x07"[..], // not a definition
        b"\x14_S5_\x12\x05\x02\x01\x0A\x07",
        b"\x08_S5_",
        b"\x08_S5_\x12",
        b"\x08_S5_\x12\x00\x02\x01\x01",
        b"\x08_S5_\x12\x01\x02\x01\x01",
        b"\x08_S5_\x12\x3F\x02\x01\x01", // longer than the table
        b"\x08_S5_\x12\xFF\xFF\xFF\xFF\x02\x01\x01",
        b"\x08_S5_\x12\xC5\x00",
        b"\x08_S5_\x12\x03\x02\x01\x01", // the second value is outside
        b"\x08_S5_\x12\x05\x02\x01\x0A\x08", // too large
        b"\x08_S5_\x12\x02\x00",
        b"\x08_S5_\x12\x08\x02\x0C\xFF\xFF\xFF\xFF\x01",
    ] {
        assert_eq!(find_off(bad), None, "{bad:?}");
    }
    assert_eq!(find_off(b"\x08_S5_\x12\x01\x08_S5_\x12\x04\x02\x01\x01"), Some([1, 1]), "goes on after a bad one");
}

/// Anything in the tables, with right checksums, so that it is looked at
#[test]
fn hostile_tables() {
    let whole = computer();
    let mut random = 1u32;
    let mut next = || {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        (random >> 8) as usize
    };
    let lens = [(ROOT, 36), (RSDT, 44), (XSDT, 52), (FADT, 244), (DSDT, HEADER + S5.len()), (SSDT, 43)];
    for _ in 0..200_000 {
        let mut m = whole.clone();
        for _ in 0..1 + next() % 3 {
            let (at, len) = lens[next() % lens.len()];
            m[at + next() % len] = [0, 1, 0x7F, 0xFF, next() as u8][next() % 5];
        }
        m.truncate(if next() % 4 == 0 { next() % whole.len() } else { whole.len() });
        for (at, len) in lens {
            if at + len <= m.len() {
                if at == ROOT {
                    seal(&mut m[at..], 8, 20);
                    seal(&mut m[at..], 32, 36);
                } else {
                    seal(&mut m[at..], 9, len);
                }
            }
        }
        let _ = look(&m);
    }
    // Lists that contain themselves, and addresses at the end of everything
    for entry in [XSDT as u64, ROOT as u64, 0, u64::MAX, u64::MAX - 35] {
        let mut m = whole.clone();
        put_table(&mut m, XSDT, b"XSDT", &entry.to_le_bytes());
        put_table(&mut m, RSDT, b"RSDT", &(entry as u32).to_le_bytes());
        assert!(look(&m).is_err());
    }
    // A table that claims to be huge is not read.
    for len in [0, 35, 0x0100_0000, u32::MAX] {
        let mut m = whole.clone();
        m[FADT + 4..FADT + 8].copy_from_slice(&len.to_le_bytes());
        let result = read(ROOT as u64, |at, len| {
            assert!(len <= MAX_TABLE);
            m.get(at as usize..at as usize + len).map(<[u8]>::to_vec)
        });
        assert!(result.is_err());
    }
}
