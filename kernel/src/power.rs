//! The end of the system: programs first, then the disks, the other drivers, and
//! at last the computer. Every step has a time limit, so that nothing that is
//! stuck can keep the computer on.
//!
//! Files need no step of their own. `fs::cfs` has every change on the disk before
//! it returns, and programs finish the calls that they are in.
use crate::drivers::service;
use crate::sched::{self, Pid};
use crate::{acpi, arch, fs, log};
use abi::{Errno, Power};
use alloc::format;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

/// For programs: longer than one request to a disk may take
const PROGRAMS_MS: u64 = 20_000;
const DRIVERS_MS: u64 = 5_000;

/// What a program has asked for, as in `abi::Power`, or 0
static WANTED: AtomicU64 = AtomicU64::new(0);
/// The first program. The system ends with it.
static INIT: AtomicU64 = AtomicU64::new(0);

/// The one place that decides who may end the system: only its own programs.
/// shortcut: goes by the name of the caller's file, and an application's file can
/// have the same name; the policy for applications has to replace this.
fn may_end(program: &str) -> bool {
    fs::resolve(&format!("/bin/{program}")).is_ok()
}

/// `Sys::Power`. The rest happens in the task that waits for init.
pub fn request(program: &str, how: u64) -> Result<(), Errno> {
    let how = Power::from_raw(how).ok_or(Errno::Invalid)?;
    if !may_end(program) {
        return Err(Errno::Denied);
    }
    WANTED.store(how as u64, SeqCst);
    let _ = sched::kill(INIT.load(SeqCst));
    Ok(())
}
pub fn set_init(pid: Pid) {
    INIT.store(pid, SeqCst);
    if WANTED.load(SeqCst) != 0 {
        let _ = sched::kill(pid); // it was faster
    }
}

/// Repeat `done` until it is true. It is told whether this task has children left.
fn wait(limit_ms: u64, what: &str, mut done: impl FnMut(bool) -> bool) {
    let start = sched::uptime_ms();
    loop {
        // Processes whose parent has ended are ours to collect.
        let any = loop {
            match sched::collect(None, false) {
                Ok(_) => {}
                Err(e) => break e != Errno::NoChild,
            }
        };
        if done(any) {
            return;
        }
        if sched::uptime_ms() - start > limit_ms {
            return log!("{what} did not end in time");
        }
        sched::sleep_ms(5);
    }
}

/// init has ended with `code`, by itself or because of `request`.
pub fn end(code: i64, in_test: bool) -> ! {
    let wanted = Power::from_raw(WANTED.load(SeqCst));
    // If init failed, somebody should be able to read why.
    let how = wanted.or((code == 0).then_some(Power::Off));
    log!("stopping the system");
    wait(PROGRAMS_MS, "programs", |_| sched::kill_all_but(&service::pids()) == 0);
    service::stop_all();
    // Once the supervisors are gone, no device writes to memory any more.
    wait(DRIVERS_MS, "drivers", |any| !any);
    if how == Some(Power::Restart) {
        log!("restarting");
        acpi::restart();
    }
    if in_test {
        // QEMU's debug device ends the emulator with status 2 * value + 1.
        unsafe { arch::outb(0xF4, if how.is_some() { 0x10 } else { 0x11 }) };
    }
    if how.is_some() {
        log!("turning the computer off");
        acpi::turn_off();
    }
    log!("The system has stopped. You can turn the computer off now.");
    arch::halt_forever()
}
