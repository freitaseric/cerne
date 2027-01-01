//! Locks. This kernel runs on one CPU, so "interrupts off" means "nobody else
//! runs". Every primitive here relies on that; going multi-core starts here.
use crate::{arch, sched};
use abi::{Errno, FOREVER};
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering::*};

/// Interrupts stay off while this lives, then return to their previous state.
pub struct IrqGuard(bool);

impl IrqGuard {
    pub fn new() -> Self {
        let was_on = arch::interrupts_enabled();
        arch::disable_interrupts();
        Self(was_on)
    }
}
impl Drop for IrqGuard {
    fn drop(&mut self) {
        if self.0 {
            arch::enable_interrupts();
        }
    }
}

/// For short critical sections, also usable from interrupt handlers.
/// The holder must not block.
pub struct SpinLock<T> {
    held: AtomicBool,
    data: UnsafeCell<T>,
}
unsafe impl<T: Send> Sync for SpinLock<T> {}
unsafe impl<T: Send> Send for SpinLock<T> {}

pub struct SpinGuard<'a, T> {
    lock: &'a SpinLock<T>,
    _irq: IrqGuard, // dropped after `held` is cleared in Drop below
}

impl<T> SpinLock<T> {
    pub const fn new(data: T) -> Self {
        Self { held: AtomicBool::new(false), data: UnsafeCell::new(data) }
    }
    #[track_caller]
    pub fn lock(&self) -> SpinGuard<'_, T> {
        let irq = IrqGuard::new();
        // With one CPU and interrupts off, a held lock can only be our own.
        // Report that bug instead of hanging.
        assert!(!self.held.swap(true, Acquire), "spinlock taken twice");
        SpinGuard { lock: self, _irq: irq }
    }
    /// The data without locking, for the last words of a dying kernel.
    /// # Safety
    /// Nothing else may run any more.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn force(&self) -> &mut T {
        &mut *self.data.get()
    }
}
impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.data.get() }
    }
}
impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.data.get() }
    }
}
impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.held.store(false, Release);
    }
}

/// Tasks waiting for a condition.
pub struct WaitQueue(SpinLock<Vec<sched::Pid>>);

impl WaitQueue {
    pub const fn new() -> Self {
        Self(SpinLock::new(Vec::new()))
    }
    /// Block until `ready` returns a value. The check and going to sleep happen
    /// with interrupts off, so a wakeup in between cannot be lost.
    pub fn wait_for<R>(&self, mut ready: impl FnMut() -> Option<R>) -> R {
        loop {
            let _irq = IrqGuard::new();
            if let Some(r) = ready() {
                return r;
            }
            self.enlist();
            sched::block();
        }
    }
    fn enlist(&self) {
        let me = sched::current_pid();
        let mut waiting = self.0.lock();
        if !waiting.contains(&me) {
            waiting.push(me);
        }
    }
    /// Like `wait_for`, but gives up after a time and, if `interruptible`, when
    /// the waiting process is killed.
    pub fn wait_limited<R>(
        &self, timeout_ms: u64, interruptible: bool, ready: impl FnMut() -> Option<R>,
    ) -> Result<R, Errno> {
        wait_many(&[self], timeout_ms, interruptible, ready)
    }
    pub fn wake_all(&self) {
        // Drain in place: keeps the buffer, so waking never allocates.
        for pid in self.0.lock().drain(..) {
            sched::wake(pid);
        }
    }
}

/// Like `WaitQueue::wait_limited`, for a condition that depends on several queues.
pub fn wait_many<R>(
    queues: &[&WaitQueue], timeout_ms: u64, interruptible: bool, mut ready: impl FnMut() -> Option<R>,
) -> Result<R, Errno> {
    let deadline = (timeout_ms != FOREVER).then(|| sched::deadline(timeout_ms));
    let mut slept = false;
    let result = loop {
        let _irq = IrqGuard::new();
        if let Some(r) = ready() {
            break Ok(r);
        }
        if interruptible && sched::current_killed() {
            break Err(Errno::Interrupted);
        }
        if timeout_ms == 0 || deadline.is_some_and(|d| !sched::set_alarm(d)) {
            break Err(Errno::TimedOut);
        }
        queues.iter().for_each(|q| q.enlist());
        slept = true;
        sched::block();
    };
    if slept {
        if let Some(d) = deadline {
            sched::clear_alarm(d);
        }
        // The queues that did not wake us still list us.
        let me = sched::current_pid();
        queues.iter().for_each(|q| q.0.lock().retain(|&p| p != me));
    }
    result
}

/// A lock whose waiters sleep. For long operations such as disk access; not
/// usable from interrupt handlers.
pub struct Mutex<T> {
    held: AtomicBool,
    waiters: WaitQueue,
    data: UnsafeCell<T>,
}
unsafe impl<T: Send> Sync for Mutex<T> {}
unsafe impl<T: Send> Send for Mutex<T> {}

pub struct MutexGuard<'a, T>(&'a Mutex<T>);

impl<T> Mutex<T> {
    pub const fn new(data: T) -> Self {
        Self { held: AtomicBool::new(false), waiters: WaitQueue::new(), data: UnsafeCell::new(data) }
    }
    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.waiters.wait_for(|| (!self.held.swap(true, Acquire)).then_some(()));
        MutexGuard(self)
    }
}
impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.0.data.get() }
    }
}
impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.0.data.get() }
    }
}
impl<T> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.0.held.store(false, Release);
        self.0.waiters.wake_all();
    }
}
