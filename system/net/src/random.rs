//! Numbers that nobody can predict, for `netstack`.
use alloc::{boxed::Box, vec::Vec};
use core::arch::x86_64::{__cpuid, _rdrand64_step, _rdtsc};
use package::sha256;
use user::{pid, read_text, yield_now};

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
    let mut state = sha256(&seed);
    Box::new(move || {
        let mut input = [0; 40];
        input[..32].copy_from_slice(&state);
        input[32..].copy_from_slice(&time().to_le_bytes());
        // One half is the number, and never used again. The other is the next secret.
        let out = sha256(&input);
        input[39] ^= 0xFF;
        state = sha256(&input);
        u32::from_le_bytes([out[0], out[1], out[2], out[3]])
    })
}
