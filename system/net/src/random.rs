//! Numbers that nobody can predict, for `netstack`.
use alloc::{boxed::Box, vec::Vec};
use core::arch::x86_64::{__cpuid, _rdrand64_step, _rdtsc};
use package::Sha512;
use user::{pid, read_text, yield_now};

fn hash(data: &[u8]) -> [u8; 64] {
    let mut h = Sha512::default();
    h.update(data);
    h.finish()
}
#[target_feature(enable = "rdrand")]
fn rdrand() -> Option<u64> {
    let mut n = 0;
    (0..10).any(|_| _rdrand64_step(&mut n) == 1).then_some(n)
}

/// A secret, mixed again for every number. It comes from the CPU's generator. On
/// CPUs without one (Intel before 2012, AMD before 2015) there is only the time,
/// to the clock cycle, and how long the kernel takes to switch tasks: hard to
/// guess from outside, but not a good source.
pub fn source() -> netstack::Random {
    let time = || unsafe { _rdtsc() };
    let mut seed = Vec::from(read_text("/dev/clock").unwrap_or_default());
    seed.extend(pid().to_le_bytes());
    let has_rdrand = __cpuid(1).ecx & 1 << 30 != 0;
    for _ in 0..64 {
        yield_now();
        seed.extend(time().to_le_bytes());
        if has_rdrand {
            seed.extend(unsafe { rdrand() }.unwrap_or(0).to_le_bytes());
        }
    }
    let mut state = hash(&seed);
    Box::new(move || {
        // One part is the number, and never used again. The other is the next secret.
        state = hash(&[&state[..32], &time().to_le_bytes()].concat());
        u32::from_le_bytes([state[32], state[33], state[34], state[35]])
    })
}
