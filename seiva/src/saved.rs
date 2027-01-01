//! State that can be written down, to carry it over a hot reload.
use alloc::{string::String, vec::Vec};

/// For your own types, write and read the fields with their implementations,
/// in the same order.
pub trait Saved: Sized {
    fn save(&self, out: &mut Vec<u8>);
    /// None if the bytes do not fit, as after the type has changed
    fn load(from: &mut &[u8]) -> Option<Self>;
}

fn take<'a>(from: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (bytes, rest) = from.split_at_checked(n)?;
    *from = rest;
    Some(bytes)
}

macro_rules! numbers {
    ($($t:ty)*) => {$(
        impl Saved for $t {
            fn save(&self, out: &mut Vec<u8>) {
                out.extend(self.to_le_bytes());
            }
            fn load(from: &mut &[u8]) -> Option<Self> {
                Some(<$t>::from_le_bytes(take(from, size_of::<$t>())?.try_into().ok()?))
            }
        }
    )*};
}
numbers!(u8 u16 u32 u64 usize i8 i16 i32 i64);

impl Saved for bool {
    fn save(&self, out: &mut Vec<u8>) {
        out.push(*self as u8);
    }
    fn load(from: &mut &[u8]) -> Option<Self> {
        u8::load(from).map(|b| b != 0)
    }
}
impl Saved for String {
    fn save(&self, out: &mut Vec<u8>) {
        self.len().save(out);
        out.extend(self.as_bytes());
    }
    fn load(from: &mut &[u8]) -> Option<Self> {
        let length = usize::load(from)?;
        String::from_utf8(take(from, length)?.to_vec()).ok()
    }
}
impl<T: Saved> Saved for Option<T> {
    fn save(&self, out: &mut Vec<u8>) {
        self.is_some().save(out);
        if let Some(v) = self {
            v.save(out);
        }
    }
    fn load(from: &mut &[u8]) -> Option<Self> {
        if bool::load(from)? { T::load(from).map(Some) } else { Some(None) }
    }
}
impl<T: Saved> Saved for Vec<T> {
    fn save(&self, out: &mut Vec<u8>) {
        self.len().save(out);
        self.iter().for_each(|v| v.save(out));
    }
    fn load(from: &mut &[u8]) -> Option<Self> {
        (0..usize::load(from)?).map(|_| T::load(from)).collect()
    }
}
impl<A: Saved, B: Saved> Saved for (A, B) {
    fn save(&self, out: &mut Vec<u8>) {
        self.0.save(out);
        self.1.save(out);
    }
    fn load(from: &mut &[u8]) -> Option<Self> {
        Some((A::load(from)?, B::load(from)?))
    }
}
