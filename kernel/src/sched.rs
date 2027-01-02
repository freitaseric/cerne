//! Tasks and the preemptive scheduler.
//!
//! Fair scheduling: each task accumulates "virtual time", CPU cycles divided by
//! its weight, and the ready task with the least runs next. Nobody starves, and
//! CPU shares are proportional to weight.
use crate::arch::{self, interrupts::TICKS_PER_SEC, FpuState};
use crate::file::Handle;
use crate::mm::{kstack::KernelStack, paging, user::UserMemory};
use crate::sync::{IrqGuard, SpinLock, WaitQueue};
use abi::{Errno, DEFAULT_WEIGHT, FOREVER};
use alloc::{collections::{BTreeMap, BTreeSet}, format, string::String, sync::Arc, vec::Vec};
use core::cell::UnsafeCell;
use core::ops::Range;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub type Pid = u64;
pub const IDLE: Pid = 0;
/// The first kernel thread. It adopts orphans and collects their exit codes.
pub const REAPER: Pid = 1;

/// What one process may hold at a time.
pub mod limits {
    pub const PAGES: usize = 8192; // 32 MiB
    pub const FILES: usize = 64;
    pub const CHILDREN: usize = 32;
    pub const TASKS: usize = 256; // system-wide
}

pub struct Task {
    pub pid: Pid,
    pub name: String,
    stack: Option<KernelStack>, // None for idle, which keeps the boot stack
    rsp: UnsafeCell<u64>,
    fpu: UnsafeCell<FpuState>,
    root: AtomicU64,
    memory: SpinLock<Option<UserMemory>>,
    pub files: SpinLock<Vec<Option<Handle>>>,
    /// I/O ports this process may use directly. Only drivers have any.
    ports: Vec<Range<u16>>,
    is_process: bool,
}
// rsp and fpu are touched only by the context switch, with interrupts off.
unsafe impl Sync for Task {}

impl Task {
    pub fn with_memory<R>(&self, f: impl FnOnce(&mut UserMemory) -> Result<R, Errno>) -> Result<R, Errno> {
        f(self.memory.lock().as_mut().ok_or(Errno::Fault)?)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Ready,
    Running,
    Blocked,
    Zombie(i64),
}

struct Entry {
    task: Arc<Task>,
    parent: Pid,
    state: State,
    weight: u64,
    vtime: u64,
    cycles: u64,
    killed: bool,
}

struct Scheduler {
    tasks: BTreeMap<Pid, Entry>,
    ready: BTreeSet<(u64, Pid)>,
    sleepers: BTreeSet<(u64, Pid)>,
    current: Pid,
    next_pid: Pid,
    /// Never decreases. New and woken tasks start here, so having slept does
    /// not earn a backlog of CPU time.
    min_vtime: u64,
    charged_at: u64,
    ticks: u64,
    reschedule: bool,
}

static SCHED: SpinLock<Scheduler> = SpinLock::new(Scheduler {
    tasks: BTreeMap::new(),
    ready: BTreeSet::new(),
    sleepers: BTreeSet::new(),
    current: IDLE,
    next_pid: 0,
    min_vtime: 0,
    charged_at: 0,
    ticks: 0,
    reschedule: false,
});

impl Scheduler {
    fn entry(&mut self, pid: Pid) -> &mut Entry {
        self.tasks.get_mut(&pid).expect("task exists")
    }

    /// Bill the running task for the cycles since the last call.
    fn charge(&mut self) {
        let now = arch::cycles();
        let used = now.saturating_sub(self.charged_at);
        self.charged_at = now;
        let current = self.current;
        let e = self.entry(current);
        e.cycles += used;
        if current != IDLE {
            e.vtime += used * DEFAULT_WEIGHT / e.weight;
            let vtime = e.vtime;
            let least = self.ready.first().map_or(vtime, |r| r.0.min(vtime));
            self.min_vtime = self.min_vtime.max(least);
        }
    }

    fn add(&mut self, task: Arc<Task>, parent: Pid, weight: u64) {
        let (pid, vtime) = (task.pid, self.min_vtime);
        self.tasks.insert(pid, Entry { task, parent, state: State::Ready, weight, vtime, cycles: 0, killed: false });
        self.ready.insert((vtime, pid));
        self.reschedule = true;
    }

    fn wake(&mut self, pid: Pid) {
        let min = self.min_vtime;
        let Some(e) = self.tasks.get_mut(&pid).filter(|e| e.state == State::Blocked) else { return };
        e.state = State::Ready;
        e.vtime = e.vtime.max(min);
        let vtime = e.vtime;
        self.ready.insert((vtime, pid));
        self.check_preemption();
    }

    fn check_preemption(&mut self) {
        let current = self.current;
        let running = if current == IDLE { u64::MAX } else { self.entry(current).vtime };
        if self.ready.first().is_some_and(|r| r.0 < running) {
            self.reschedule = true;
        }
    }
}

fn new_task(pid: Pid, name: String, stack: Option<KernelStack>, memory: Option<UserMemory>) -> Task {
    Task {
        pid,
        name,
        rsp: UnsafeCell::new(0),
        stack,
        fpu: UnsafeCell::new(FpuState::new()),
        root: AtomicU64::new(memory.as_ref().map_or_else(paging::kernel_root, |m| m.root())),
        is_process: memory.is_some(),
        memory: SpinLock::new(memory),
        files: SpinLock::new(Vec::new()),
        ports: Vec::new(),
    }
}

/// Turn the boot code into the idle task.
pub fn init() {
    let idle = Arc::new(new_task(IDLE, "idle".into(), None, None));
    let mut s = SCHED.lock();
    s.tasks.insert(
        IDLE,
        Entry { task: idle, parent: IDLE, state: State::Running, weight: 1, vtime: 0, cycles: 0, killed: false },
    );
    s.next_pid = REAPER;
    s.charged_at = arch::cycles();
}

pub fn idle() -> ! {
    yield_now();
    loop {
        arch::wait_for_interrupt();
    }
}

/// Create a task that starts in `entry(arg)` in kernel mode. If this fails,
/// `entry` never runs and `arg` still belongs to the caller.
pub fn spawn(
    name: &str, entry: extern "C" fn(u64) -> !, arg: u64,
    memory: Option<UserMemory>, files: Vec<Option<Handle>>, ports: Vec<Range<u16>>,
) -> Result<Pid, Errno> {
    let stack = KernelStack::new()?;
    // What switch_context pops, then the address it returns to.
    let trampoline = arch::task_trampoline as *const () as u64;
    let initial: [u64; 7] = [0, 0, 0, arg, 0, entry as *const () as u64, trampoline];
    let rsp = stack.top() - 56;
    unsafe { (rsp as *mut [u64; 7]).write(initial) };

    let mut task = new_task(0, name.into(), Some(stack), memory);
    *task.rsp.get_mut() = rsp;
    task.files = SpinLock::new(files);
    task.ports = ports;

    let mut s = SCHED.lock();
    let parent = s.current;
    let children = s.tasks.values().filter(|e| e.parent == parent).count();
    if parent != IDLE && (children >= limits::CHILDREN || s.tasks.len() >= limits::TASKS) {
        drop(s); // dropping `task` needs other locks
        return Err(Errno::Quota);
    }
    task.pid = s.next_pid;
    s.next_pid += 1;
    let weight = if parent == IDLE { DEFAULT_WEIGHT } else { s.entry(parent).weight };
    let pid = task.pid;
    s.add(Arc::new(task), parent, weight);
    Ok(pid)
}

pub fn current_pid() -> Pid {
    SCHED.lock().current
}
pub fn current() -> Arc<Task> {
    let mut s = SCHED.lock();
    let pid = s.current;
    s.entry(pid).task.clone()
}

/// Give the CPU to the ready task with the least virtual time.
fn schedule() {
    let _irq = IrqGuard::new();
    let (prev, next) = {
        let mut s = SCHED.lock();
        s.charge();
        s.reschedule = false;
        let prev = s.current;
        let e = s.entry(prev);
        if e.state == State::Running {
            e.state = State::Ready;
            let key = (e.vtime, prev);
            if prev != IDLE {
                s.ready.insert(key);
            }
        }
        let next = s.ready.pop_first().map_or(IDLE, |r| r.1);
        s.entry(next).state = State::Running;
        s.current = next;
        if next == prev {
            return;
        }
        // Raw pointers, because a reference count held across the switch would
        // leak if `prev` never runs again. The task table keeps both alive.
        (Arc::as_ptr(&s.entry(prev).task), Arc::as_ptr(&s.entry(next).task))
    };
    unsafe {
        let (prev, next) = (&*prev, &*next);
        if let Some(stack) = &next.stack {
            arch::segments::set_kernel_stack(stack.top());
        }
        arch::segments::set_ports(next.pid, &next.ports);
        let root = next.root.load(Relaxed);
        if root != prev.root.load(Relaxed) {
            arch::load_page_table(root);
        }
        FpuState::save(prev.fpu.get());
        FpuState::restore(next.fpu.get());
        arch::switch_context(prev.rsp.get(), *next.rsp.get());
    }
}

pub fn yield_now() {
    schedule();
}
pub fn reschedule_if_needed() {
    let needed = SCHED.lock().reschedule;
    if needed {
        schedule();
    }
}

/// Stop running until `wake`. Call with interrupts off, after arranging for the
/// wakeup, or it may be missed.
pub fn block() {
    debug_assert!(!arch::interrupts_enabled());
    {
        let mut s = SCHED.lock();
        let pid = s.current;
        assert!(pid != IDLE, "the idle task cannot block");
        s.entry(pid).state = State::Blocked;
    }
    schedule();
}
pub fn wake(pid: Pid) {
    SCHED.lock().wake(pid);
}

pub fn timer_tick() {
    let mut s = SCHED.lock();
    s.ticks += 1;
    s.charge();
    while let Some(&(at, pid)) = s.sleepers.first() {
        if at > s.ticks {
            break;
        }
        s.sleepers.pop_first();
        s.wake(pid);
    }
    s.check_preemption();
}
pub fn uptime_ms() -> u64 {
    SCHED.lock().ticks * 1000 / TICKS_PER_SEC
}
/// The tick at which `ms` milliseconds from now have fully passed.
pub fn deadline(ms: u64) -> u64 {
    // One extra tick, because the current one is already partly over.
    SCHED.lock().ticks + (ms.min(u64::MAX / 2000) * TICKS_PER_SEC).div_ceil(1000) + 1
}
/// Have the current task woken at `deadline`. False if that has passed.
pub fn set_alarm(deadline: u64) -> bool {
    let mut s = SCHED.lock();
    let key = (deadline, s.current);
    s.ticks < deadline && {
        s.sleepers.insert(key);
        true
    }
}
pub fn clear_alarm(deadline: u64) {
    let mut s = SCHED.lock();
    let key = (deadline, s.current);
    s.sleepers.remove(&key);
}
pub fn sleep_ms(ms: u64) {
    // Nobody wakes this queue: the wait ends by time, or by being killed.
    let _ = WaitQueue::new().wait_limited(ms.min(FOREVER - 1), true, || None::<()>);
}

/// Ask a process to end. It does so before it next runs in user mode; waits
/// that could be long are cut short.
pub fn kill(pid: Pid) -> Result<(), Errno> {
    let mut s = SCHED.lock();
    let e = s.tasks.get_mut(&pid).filter(|e| !matches!(e.state, State::Zombie(_))).ok_or(Errno::NotFound)?;
    if !e.task.is_process {
        return Err(Errno::Denied);
    }
    e.killed = true;
    s.wake(pid);
    Ok(())
}
/// The same for all processes but these. Returns how many have not ended yet.
pub fn kill_all_but(kept: &[Pid]) -> usize {
    let mut s = SCHED.lock();
    let ends = |e: &Entry| e.task.is_process && !matches!(e.state, State::Zombie(_)) && !kept.contains(&e.task.pid);
    let pids: Vec<Pid> = s.tasks.values().filter(|e| ends(e)).map(|e| e.task.pid).collect();
    for &pid in &pids {
        s.entry(pid).killed = true;
        s.wake(pid);
    }
    pids.len()
}
pub fn current_killed() -> bool {
    let mut s = SCHED.lock();
    let pid = s.current;
    s.entry(pid).killed
}

/// Lower the caller's CPU share; returns the previous weight.
pub fn lower_weight(weight: u64) -> Result<u64, Errno> {
    let mut s = SCHED.lock();
    s.charge();
    let pid = s.current;
    let e = s.entry(pid);
    if weight == 0 {
        return Err(Errno::Invalid);
    }
    if weight > e.weight {
        return Err(Errno::Denied);
    }
    Ok(core::mem::replace(&mut e.weight, weight))
}

/// End the current task and release what it holds. Only the kernel stack and
/// the exit code remain until the parent collects them.
pub fn exit(code: i64) -> ! {
    {
        let task = current();
        let files = core::mem::take(&mut *task.files.lock());
        drop(files);
        // Leave the address space before freeing it.
        let memory = {
            let mut m = task.memory.lock();
            let root = paging::kernel_root();
            task.root.store(root, Relaxed);
            arch::load_page_table(root);
            m.take()
        };
        drop(memory);
    }
    arch::disable_interrupts();
    {
        let mut s = SCHED.lock();
        let pid = s.current;
        assert!(pid > REAPER, "the reaper must not exit");
        for e in s.tasks.values_mut().filter(|e| e.parent == pid) {
            e.parent = REAPER;
        }
        let e = s.entry(pid);
        e.state = State::Zombie(code);
        let parent = e.parent;
        s.wake(parent);
        s.wake(REAPER);
    }
    schedule();
    unreachable!("a finished task was scheduled");
}

/// Wait for a child (any, if `pid` is None) to finish and collect its exit code.
pub fn wait(pid: Option<Pid>) -> Result<(Pid, i64), Errno> {
    collect(pid, true)
}
/// Like `wait`, but without `patient` fail with `TimedOut` instead of waiting.
pub fn collect(pid: Option<Pid>, patient: bool) -> Result<(Pid, i64), Errno> {
    loop {
        let _irq = IrqGuard::new();
        let finished = {
            let mut s = SCHED.lock();
            let me = s.current;
            let mut any = false;
            let found = s.tasks.iter().find_map(|(&p, e)| {
                if p == IDLE || e.parent != me || pid.is_some_and(|want| want != p) {
                    return None;
                }
                any = true;
                match e.state {
                    State::Zombie(code) => Some((p, code)),
                    _ => None,
                }
            });
            if !any {
                return Err(Errno::NoChild);
            }
            if found.is_none() && s.entry(me).killed {
                return Err(Errno::Interrupted);
            }
            found.map(|(p, code)| (s.tasks.remove(&p), p, code))
        };
        match finished {
            Some((entry, pid, code)) => {
                drop(entry); // frees the kernel stack, outside the scheduler lock
                return Ok((pid, code));
            }
            None if patient => block(),
            None => return Err(Errno::TimedOut),
        }
    }
}

pub fn report() -> String {
    // Copy first: a task's own locks must not be taken under the scheduler's.
    let rows: Vec<_> = {
        let mut s = SCHED.lock();
        s.charge();
        s.tasks.values().map(|e| (e.task.clone(), e.parent, e.state, e.weight, e.cycles)).collect()
    };
    let mut out = format!("{:>4} {:>6} {:>6} {:>9} {:>6}  {:<10} name\n", "pid", "parent", "weight", "Mcycles", "KiB", "state");
    for (t, parent, state, weight, cycles) in rows {
        let kib = t.memory.lock().as_ref().map_or(0, |m| m.pages() * 4);
        let state = format!("{state:?}");
        out += &format!("{:>4} {:>6} {:>6} {:>9} {:>6}  {:<10} {}\n", t.pid, parent, weight, cycles / 1_000_000, kib, state, t.name);
    }
    out
}
