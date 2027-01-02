//! Ed25519 signatures, as in RFC 8032: pure, without context or prehashing.
//!
//! `verify` is strict, so there is one way to write each key and signature:
//! - S has to be below the order L of the group;
//! - a key has to be the canonical encoding of a point, and not one of the eight
//!   points of small order, for which anyone can make signatures;
//! - the equation is checked without the cofactor: [S]B - [k]A has to have exactly
//!   the encoding R. This is stricter than [8][S]B = [8]R + [8][k]A, and what most
//!   other implementations do. An R that is no point cannot pass either.
//!
//! Signing does the same operations on the same addresses for every key. That is
//! as far as plain Rust goes: the compiler is free to turn the masks into
//! branches, some CPUs multiply small numbers faster, and copies of the secret
//! stay in memory. It is meant for the developer's computer, not for a server
//! where strangers can measure the time.
//!
//! Speed is no goal: doubling is adding a point to itself, and nothing is
//! computed in advance. A signature still takes less than a millisecond to check.
use crate::sha512::Sha512;
use core::hint::black_box;

pub type Key = [u8; 32];
pub type Signature = [u8; 64];

/// A number modulo 2^255 - 19, as the sum of `limb[i]` * 2^(51 i). Between the
/// operations, limbs are below 2^52. `mul` takes limbs below 2^54, so sums of two
/// need no carrying.
#[derive(Clone, Copy)]
struct Field([u64; 5]);

const MASK: u64 = (1 << 51) - 1;
const ZERO: Field = Field([0; 5]);
const ONE: Field = Field([1, 0, 0, 0, 0]);
/// -121665 / 121666
const D: Field = Field([0x34dca135978a3, 0x1a8283b156ebd, 0x5e7a26001c029, 0x739c663a03cbb, 0x52036cee2b6ff]);
const SQRT_MINUS_1: Field = Field([0x61b274a0ea0b0, 0xd5a5fc8f189d, 0x7ef5e9cbd0c60, 0x78595a6804c9e, 0x2b8324804fc1d]);

impl Field {
    /// Ignores the highest bit.
    fn decode(bytes: &[u8; 32]) -> Self {
        let w: [u64; 4] = words(bytes);
        Self([w[0], w[0] >> 51 | w[1] << 13, w[1] >> 38 | w[2] << 26, w[2] >> 25 | w[3] << 39, w[3] >> 12].map(|l| l & MASK))
    }
    /// The canonical encoding, of the number below 2^255 - 19
    fn encode(self) -> [u8; 32] {
        let mut l = self.carry().carry().0; // below 2^255 now
        // 1 if it is 2^255 - 19 or more
        let more = l.iter().fold(19, |carry, l| (l + carry) >> 51);
        l[0] += 19 * more;
        for i in 0..4 {
            l[i + 1] += l[i] >> 51;
            l[i] &= MASK;
        }
        l[4] &= MASK;
        let w = [l[0] | l[1] << 51, l[1] >> 13 | l[2] << 38, l[2] >> 26 | l[3] << 25, l[3] >> 39 | l[4] << 12];
        let mut out = [0; 32];
        out.chunks_exact_mut(8).zip(w).for_each(|(o, w)| o.copy_from_slice(&w.to_le_bytes()));
        out
    }
    fn carry(self) -> Self {
        let mut l = self.0;
        for i in 0..4 {
            l[i + 1] += l[i] >> 51;
            l[i] &= MASK;
        }
        l[0] += 19 * (l[4] >> 51);
        l[4] &= MASK;
        Self(l)
    }
    fn add(self, other: Self) -> Self {
        Self(core::array::from_fn(|i| self.0[i] + other.0[i]))
    }
    fn sub(self, other: Self) -> Self {
        // 16 times 2^255 - 19 is added, to stay above zero.
        let multiple = [16 * (MASK - 18), 16 * MASK, 16 * MASK, 16 * MASK, 16 * MASK];
        Self(core::array::from_fn(|i| self.0[i] + multiple[i] - other.0[i])).carry()
    }
    fn mul(self, other: Self) -> Self {
        let (a, b) = (self.0, other.0);
        let m = |i: usize, j: usize| a[i] as u128 * b[j] as u128;
        // 2^255 is 19.
        let mut r = [
            m(0, 0) + 19 * (m(1, 4) + m(2, 3) + m(3, 2) + m(4, 1)),
            m(0, 1) + m(1, 0) + 19 * (m(2, 4) + m(3, 3) + m(4, 2)),
            m(0, 2) + m(1, 1) + m(2, 0) + 19 * (m(3, 4) + m(4, 3)),
            m(0, 3) + m(1, 2) + m(2, 1) + m(3, 0) + 19 * m(4, 4),
            m(0, 4) + m(1, 3) + m(2, 2) + m(3, 1) + m(4, 0),
        ];
        let mut l = [0; 5];
        for i in 0..5 {
            l[i] = r[i] as u64 & MASK;
            if i < 4 {
                r[i + 1] += r[i] >> 51;
            }
        }
        let first = l[0] as u128 + 19 * (r[4] >> 51);
        l[0] = first as u64 & MASK;
        l[1] += (first >> 51) as u64;
        Self(l)
    }
    /// To the power of a number whose bytes are `low`, 30 times 255, and `high`
    fn power(self, low: u8, high: u8) -> Self {
        (0..255).rev().fold(ONE, |r, bit| {
            let byte = match bit / 8 {
                0 => low,
                31 => high,
                _ => 255,
            };
            let r = r.mul(r);
            if byte >> (bit % 8) & 1 == 1 { r.mul(self) } else { r }
        })
    }
    fn is_odd(self) -> bool {
        self.encode()[0] & 1 == 1
    }
}

/// A point (x / z, y / z) of the curve -x² + y² = 1 + d x² y², with t = x y / z
#[derive(Clone, Copy)]
struct Point {
    x: Field,
    y: Field,
    z: Field,
    t: Field,
}

const NEUTRAL: Point = Point { x: ZERO, y: ONE, z: ONE, t: ZERO };
/// y = 4/5
const BASE: [u8; 32] = {
    let mut b = [0x66; 32];
    b[0] = 0x58;
    b
};

impl Point {
    fn base() -> Self {
        Self::decode(&BASE).expect("a point")
    }
    /// None: this is no point, or not how it is written.
    fn decode(bytes: &[u8; 32]) -> Option<Self> {
        let y = Field::decode(bytes);
        let yy = y.mul(y);
        // x² = u / v, whose root is u v³ (u v⁷)^((p - 5) / 8), maybe times √-1
        let (u, v) = (yy.sub(ONE), yy.mul(D).add(ONE));
        let uv3 = v.mul(v).mul(v).mul(u);
        let uv7 = uv3.mul(v).mul(v).mul(v).mul(v);
        let mut x = uv3.mul(uv7.power(0xfd, 0x0f));
        if x.mul(x).mul(v).encode() != u.encode() {
            x = x.mul(SQRT_MINUS_1);
        }
        if x.is_odd() != (bytes[31] >> 7 == 1) {
            x = ZERO.sub(x);
        }
        let p = Self { x, y, z: ONE, t: x.mul(y) };
        (x.mul(x).mul(v).encode() == u.encode() && p.encode() == *bytes).then_some(p)
    }
    fn encode(self) -> [u8; 32] {
        let inverse = self.z.power(0xeb, 0x7f); // to the power of p - 2
        let mut out = self.y.mul(inverse).encode();
        out[31] |= (self.x.mul(inverse).is_odd() as u8) << 7;
        out
    }
    /// Right for any two points, equal ones too
    fn add(self, other: Self) -> Self {
        let a = self.y.sub(self.x).mul(other.y.sub(other.x));
        let b = self.y.add(self.x).mul(other.y.add(other.x));
        let c = self.t.mul(other.t).mul(D.add(D));
        let d = self.z.mul(other.z.add(other.z));
        let (e, f, g, h) = (b.sub(a), d.sub(c), d.add(c), b.add(a));
        Self { x: e.mul(f), y: g.mul(h), z: f.mul(g), t: e.mul(h) }
    }
    fn negate(self) -> Self {
        Self { x: ZERO.sub(self.x), t: ZERO.sub(self.t), ..self }
    }
    /// `n` times this point. Does not branch on `n`.
    fn times(self, n: &Scalar) -> Self {
        (0..256).rev().fold(NEUTRAL, |r, bit| {
            let twice = r.add(r);
            let more = twice.add(self);
            let mask = black_box(0u64.wrapping_sub(n[bit / 64] >> (bit % 64) & 1));
            let pick = |a: Field, b: Field| Field(core::array::from_fn(|i| a.0[i] ^ mask & (a.0[i] ^ b.0[i])));
            Self { x: pick(twice.x, more.x), y: pick(twice.y, more.y), z: pick(twice.z, more.z), t: pick(twice.t, more.t) }
        })
    }
}

/// A number with its lowest 64 bits first
type Scalar = [u64; 4];
/// The order of the group that the base point generates
const L: Scalar = [0x5812631a5cf5d3ed, 0x14def9dea2f79cd6, 0, 0x1000000000000000];

fn words<const N: usize>(bytes: &[u8]) -> [u64; N] {
    core::array::from_fn(|i| u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap()))
}
/// n - L, and 1 if that is negative
fn minus_l(n: Scalar) -> (Scalar, u64) {
    let mut borrow = 0;
    let r = core::array::from_fn(|i| {
        let d = (n[i] as u128).wrapping_sub(L[i] as u128 + borrow as u128);
        borrow = (d >> 64) as u64 & 1;
        d as u64
    });
    (r, borrow)
}
/// n modulo L, bit by bit, without branching on it
fn reduce(n: [u64; 8]) -> Scalar {
    (0..512).rev().fold([0; 4], |r: Scalar, bit| {
        let low = n[bit / 64] >> (bit % 64) & 1;
        let twice = core::array::from_fn(|i| r[i] << 1 | if i == 0 { low } else { r[i - 1] >> 63 });
        let (less, negative) = minus_l(twice);
        let mask = black_box(0u64.wrapping_sub(negative));
        core::array::from_fn(|i| less[i] ^ mask & (less[i] ^ twice[i]))
    })
}
/// a b + c modulo L
fn multiply_add(a: Scalar, b: Scalar, c: Scalar) -> Scalar {
    let mut n = [0; 8];
    n[..4].copy_from_slice(&c);
    for i in 0..4 {
        let mut carry = 0;
        for j in 0..4 {
            let sum = n[i + j] as u128 + a[i] as u128 * b[j] as u128 + carry;
            n[i + j] = sum as u64;
            carry = sum >> 64;
        }
        n[i + 4] = carry as u64;
    }
    reduce(n)
}

fn sum(parts: [&[u8]; 3]) -> [u8; 64] {
    let mut h = Sha512::default();
    parts.iter().for_each(|p| h.update(p));
    h.finish()
}
/// The secret number, and what makes the signatures unpredictable
fn expand(secret: &Key) -> (Scalar, [u8; 32]) {
    let mut h = sum([secret, &[], &[]]);
    h[0] &= 0xf8;
    h[31] = h[31] & 0x7f | 0x40;
    (words(&h), h[32..].try_into().unwrap())
}

pub fn public_key(secret: &Key) -> Key {
    Point::base().times(&expand(secret).0).encode()
}
/// `secret` is 32 random bytes.
pub fn sign(secret: &Key, message: &[u8]) -> Signature {
    let (a, prefix) = expand(secret);
    let r = reduce(words(&sum([&prefix, message, &[]])));
    let point = Point::base().times(&r).encode();
    let k = reduce(words(&sum([&point, &public_key(secret), message])));
    let mut out = [0; 64];
    out[..32].copy_from_slice(&point);
    out[32..].chunks_exact_mut(8).zip(multiply_add(k, a, r)).for_each(|(o, w)| o.copy_from_slice(&w.to_le_bytes()));
    out
}
/// Did the owner of `key` sign this message?
pub fn verify(key: &Key, message: &[u8], signature: &Signature) -> bool {
    let (r, s) = signature.split_at(32);
    let s = words(s);
    let Some(a) = Point::decode(key) else { return false };
    let small_order = (0..3).fold(a, |p, _| p.add(p)).encode() == NEUTRAL.encode();
    if small_order || minus_l(s).1 == 0 {
        return false;
    }
    let k = reduce(words(&sum([r, key, message])));
    Point::base().times(&s).add(a.negate().times(&k)).encode() == r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytes_from_hex;
    use alloc::vec::Vec;

    /// (secret, public, message, signature): all of section 7.1 of RFC 8032
    fn vectors() -> Vec<(Key, Key, Vec<u8>, Signature)> {
        let array = |t: &str| bytes_from_hex(t).unwrap().try_into().unwrap();
        let line = |l: &str| {
            let f: Vec<&str> = l.split(':').collect();
            (array(f[0]), array(f[1]), bytes_from_hex(f[2]).unwrap(), bytes_from_hex(f[3]).unwrap().try_into().unwrap())
        };
        include_str!("rfc8032-vectors.txt").lines().map(line).collect()
    }

    #[test]
    fn rfc_8032() {
        assert_eq!(vectors().iter().map(|v| v.2.len()).collect::<Vec<_>>(), [0, 1, 2, 1023, 64]);
        for (secret, public, message, signature) in vectors() {
            assert_eq!(public_key(&secret), public);
            assert_eq!(sign(&secret, &message), signature);
            assert!(verify(&public, &message, &signature));
        }
    }
    #[test]
    fn any_changed_byte_is_refused() {
        let (_, public, message, signature) = vectors().swap_remove(4);
        for bit in 0..8 {
            for i in 0..32 {
                let mut bad = public;
                bad[i] ^= 1 << bit;
                assert!(!verify(&bad, &message, &signature), "key {i}");
            }
            for i in 0..64 {
                let mut bad = signature;
                bad[i] ^= 1 << bit;
                assert!(!verify(&public, &message, &bad), "signature {i}");
                let mut bad = message.clone();
                bad[i] ^= 1 << bit;
                assert!(!verify(&public, &bad, &signature), "message {i}");
            }
        }
        assert!(!verify(&public, &message[..63], &signature));
    }
    #[test]
    fn s_has_to_be_canonical() {
        for (_, public, message, mut signature) in vectors() {
            let mut carry = 0;
            for (s, l) in signature[32..].chunks_exact_mut(8).zip(L) {
                let n = u64::from_le_bytes((*s).try_into().unwrap()) as u128 + l as u128 + carry;
                s.copy_from_slice(&(n as u64).to_le_bytes());
                carry = n >> 64;
            }
            // S + L satisfies the equation as well as S.
            let (r, s) = signature.split_at(32);
            let k = reduce(words(&sum([r, &public, &message])));
            let a = Point::decode(&public).unwrap();
            assert!(Point::base().times(&words(s)).add(a.negate().times(&k)).encode() == r);
            assert!(!verify(&public, &message, &signature));
        }
    }
    #[test]
    fn keys_of_small_order_are_refused() {
        // All of them: the multiples of a point of order 8
        let eighth = bytes_from_hex("26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05").unwrap();
        let eighth = Point::decode(&eighth.try_into().unwrap()).unwrap();
        let mut keys: Vec<Key> = (1..=8).map(|n| eighth.times(&[n, 0, 0, 0]).encode()).collect();
        assert_eq!(keys[7], NEUTRAL.encode());
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), 8);
        let mut forged = [0; 64];
        forged[32] = 1;
        let mut fits = 0;
        for key in keys {
            // R = B - [k]A and S = 1 for every multiple of A that k can amount to
            for n in 0..8 {
                let a = Point::decode(&key).unwrap();
                forged[..32].copy_from_slice(&Point::base().add(a.negate().times(&[n, 0, 0, 0])).encode());
                let k = reduce(words(&sum([&forged[..32], &key, b"message"])));
                fits += (Point::base().add(a.negate().times(&k)).encode() == forged[..32]) as u32;
                assert!(!verify(&key, b"message", &forged));
            }
        }
        assert!(fits > 8, "without the check, forgeries would pass");
    }
    #[test]
    fn only_canonical_points_decode() {
        // y = 2 is on no point. The others are p (that is 0), p + 1 (1), 1 with the
        // sign of an x that is 0, and 2^255 - 1.
        for (first, middle, last) in [(2, 0, 0), (0xed, 0xff, 0x7f), (0xee, 0xff, 0x7f), (1, 0, 0x80), (0xff, 0xff, 0x7f)] {
            let mut key = [middle; 32];
            (key[0], key[31]) = (first, last);
            assert!(Point::decode(&key).is_none(), "{first:x}");
            let (_, _, message, signature) = vectors().swap_remove(1);
            assert!(!verify(&key, &message, &signature));
        }
    }
    #[test]
    fn constants() {
        let small = |n| Field([n, 0, 0, 0, 0]);
        assert_eq!(D.mul(small(121666)).add(small(121665)).encode(), [0; 32]);
        assert_eq!(SQRT_MINUS_1.mul(SQRT_MINUS_1).add(ONE).encode(), [0; 32]);
        assert_eq!(Point::base().times(&L).encode(), NEUTRAL.encode());
        assert_eq!(reduce([u64::MAX; 8]), {
            // 2^512 - 1 = (2^256 - 1) 2^256 + (2^256 - 1)
            let (ones, shift) = ([u64::MAX; 4], reduce([0, 0, 0, 0, 1, 0, 0, 0]));
            multiply_add(ones, shift, ones)
        });
    }
}
