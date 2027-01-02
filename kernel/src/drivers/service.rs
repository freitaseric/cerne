//! Drivers that run as ordinary processes.
//!
//! The kernel decides what the process may touch (I/O ports, interrupts, a PCI
//! device), starts it, and restarts it when it dies. Requests travel as
//! messages. A request whose driver crashed, hung or answered nonsense is
//! repeated with the next instance, so operations must be safe to repeat; block
//! reads, writes and flushes are.
use super::{pci, BlockDevice, SECTOR};
use crate::arch::interrupts;
use crate::file::{Handle, OpenFile};
use crate::ipc::{self, Endpoint, Msg};
use crate::sync::{IrqGuard, SpinLock, WaitQueue};
use crate::{log, process, sched};
use abi::{block, Errno, FOREVER, MAX_MESSAGE, O_WRITE};
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use core::ops::Range;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// How often one request is tried before its caller gets an error.
const ATTEMPTS: u32 = 3;
/// Crashes in a row without one answered request before we give up.
const MAX_USELESS_STARTS: u64 = 5;
/// An instance that ran this long counts as useful even without requests.
const USEFUL_MS: u64 = 10_000;
const RESTART_WAIT_MS: u64 = 5_000;

struct Link {
    /// The running instance, or None while there is none.
    instance: Option<(Arc<Endpoint>, sched::Pid)>,
    starts: u64,
    stopped: bool,
}

/// What a driver process gets, every instance the same.
#[derive(Default)]
pub struct Grants {
    pub args: String,
    pub ports: Vec<Range<u16>>,
    pub irqs: Vec<u8>,
    /// Descriptors after DRIVER_FD
    pub handles: Vec<Handle>,
    pub device: Option<Arc<pci::Function>>,
    /// The name under which programs reach it, if they may
    pub public: Option<String>,
}

pub struct Service {
    name: &'static str,
    /// Kept in memory: a disk driver could not be reloaded from its own disk,
    /// and nobody can swap the file for something else later.
    image: Vec<u8>,
    grants: Grants,
    timeout_ms: u64,
    /// Does it answer `abi::block`?
    has_disks: AtomicBool,
    link: SpinLock<Link>,
    changed: WaitQueue,
    answered: AtomicU64,
    interrupts: AtomicU64,
}

static SERVICES: SpinLock<Vec<Arc<Service>>> = SpinLock::new(Vec::new());

impl Service {
    /// `timeout_ms` is for each request by the kernel.
    pub fn start(name: &'static str, program: &str, grants: Grants, timeout_ms: u64) -> Result<Arc<Self>, Errno> {
        let service = Arc::new(Self {
            name,
            image: process::read_image(program)?,
            grants,
            timeout_ms,
            has_disks: AtomicBool::new(false),
            link: SpinLock::new(Link { instance: None, starts: 0, stopped: false }),
            changed: WaitQueue::new(),
            answered: AtomicU64::new(0),
            interrupts: AtomicU64::new(0),
        });
        // Before it starts, so that no interrupt is missed
        SERVICES.lock().push(service.clone());
        let arg = Box::into_raw(Box::new(service.clone()));
        sched::spawn(&format!("{name}-supervisor"), supervise, arg as u64, None, vec![], vec![]).inspect_err(|_| {
            drop(unsafe { Box::from_raw(arg) });
            service.stop();
        })?;
        Ok(service)
    }

    /// End the service for good.
    pub fn stop(&self) {
        let pid = {
            let mut link = self.link.lock();
            link.stopped = true;
            link.instance.take().map(|i| i.1)
        };
        pid.map(sched::kill);
        self.changed.wake_all();
        SERVICES.lock().retain(|s| !core::ptr::eq(&**s, self));
    }
    pub fn stopped(&self) -> bool {
        self.link.lock().stopped
    }

    fn start_instance(&self) -> Result<sched::Pid, Errno> {
        let grants = &self.grants;
        let server = ipc::endpoint(grants.public.clone(), grants.irqs.clone(), grants.device.clone())?;
        let endpoint = server.0.clone();
        let console = || {
            let file = OpenFile::open("/dev/console", O_WRITE).or_else(|_| OpenFile::open("/dev/null", O_WRITE));
            file.ok().map(Handle::File)
        };
        let mut files = vec![None, console(), console(), Some(Handle::Server(Arc::new(server)))];
        files.extend(grants.handles.iter().cloned().map(Some));
        if let Some(device) = &grants.device {
            device.listen();
        }
        // It must not run before `link` knows it: a message from its device would
        // be lost, and is not repeated.
        let irq = IrqGuard::new();
        let pid = process::spawn_image(self.name, &self.image, grants.args.as_bytes(), files, grants.ports.clone())?;
        let stopped = {
            let mut link = self.link.lock();
            if !link.stopped {
                link.instance = Some((endpoint, pid));
            }
            link.starts += 1;
            link.stopped
        };
        drop(irq);
        if stopped {
            let _ = sched::kill(pid);
        }
        self.changed.wake_all();
        Ok(pid)
    }

    /// Send a request, surviving driver crashes. `valid` inspects successful
    /// answers; the driver is not trusted to get them right.
    fn request(&self, msg: &Msg, valid: impl Fn(&Msg) -> bool) -> Result<Msg, Errno> {
        self.try_request(msg, ATTEMPTS, valid)
    }
    fn try_request(&self, msg: &Msg, attempts: u32, valid: impl Fn(&Msg) -> bool) -> Result<Msg, Errno> {
        for attempt in 0..attempts {
            let (endpoint, pid) = self
                .changed
                .wait_limited(RESTART_WAIT_MS, false, || {
                    let link = self.link.lock();
                    if link.stopped {
                        return Some(Err(Errno::Io));
                    }
                    link.instance.clone().map(Ok)
                })
                .unwrap_or(Err(Errno::Io))?;
            let problem = match endpoint.call(Msg { attempt, ..msg.clone() }, self.timeout_ms, false) {
                Ok(answer) if answer.op != 0 => {
                    self.answered.fetch_add(1, Relaxed);
                    return Err(Errno::Io); // the driver works, the device does not
                }
                Ok(answer) if valid(&answer) => {
                    self.answered.fetch_add(1, Relaxed);
                    return Ok(answer);
                }
                Ok(_) => "gave an invalid answer",
                Err(Errno::TimedOut) => "stopped responding",
                Err(Errno::PeerGone) => "died during a request",
                Err(e) => return Err(e),
            };
            log!("driver {} (pid {pid}) {problem}", self.name);
            let _ = sched::kill(pid);
            let old = {
                let mut link = self.link.lock();
                // Another caller may have noticed first.
                let same = link.instance.as_ref().is_some_and(|i| i.1 == pid);
                if same { link.instance.take() } else { None }
            };
            drop(old);
        }
        Err(Errno::Io)
    }
}

/// The running drivers
pub fn pids() -> Vec<sched::Pid> {
    SERVICES.lock().iter().filter_map(|s| s.link.lock().instance.as_ref().map(|i| i.1)).collect()
}
/// End all drivers for good, those of disks in the way that disks want it. Each
/// gets one chance: a request that is late must not keep the computer on.
pub fn stop_all() {
    let services = SERVICES.lock().clone();
    for s in services {
        if s.has_disks.load(Relaxed) {
            if let Err(e) = s.try_request(&Msg { op: block::STOP, ..Msg::default() }, 1, |_| true) {
                log!("driver {} could not stop its disks: {e:?}", s.name);
            }
        }
        s.stop();
    }
}

/// Forward a hardware interrupt to the drivers that wait for it.
pub fn interrupt(irq: u8) {
    for s in SERVICES.lock().iter().filter(|s| s.grants.irqs.contains(&irq)) {
        s.interrupts.fetch_add(1, Relaxed);
        match &s.link.lock().instance {
            Some((endpoint, _)) => endpoint.interrupt(irq),
            None => interrupts::mask(irq), // until the next instance waits for it
        }
    }
}
/// An interrupt by message that no driver uses. Taken once a service has it.
pub fn free_message() -> Result<u8, Errno> {
    let services = SERVICES.lock();
    let taken = |irq: &u8| services.iter().any(|s| s.grants.irqs.contains(irq));
    let mut all = interrupts::MESSAGES;
    all.find(|irq| !taken(irq)).ok_or(Errno::Busy)
}
/// "dev:<prefix><n>", with the first number that no driver uses
pub fn free_name(prefix: &str) -> String {
    let services = SERVICES.lock();
    let taken = |name: &String| services.iter().any(|s| s.grants.public.as_ref() == Some(name));
    (0..).map(|n| format!("{}{prefix}{n}", abi::driver::PREFIX)).find(|name| !taken(name)).unwrap()
}

/// One kernel thread per service.
extern "C" fn supervise(arg: u64) -> ! {
    {
        let service = *unsafe { Box::from_raw(arg as *mut Arc<Service>) };
        let mut useless = 0;
        while !service.stopped() {
            let before = service.answered.load(Relaxed);
            let started = sched::uptime_ms();
            let mut served = false;
            match service.start_instance() {
                Ok(pid) => {
                    let code = sched::wait(Some(pid)).map_or(0, |r| r.1);
                    // However it ended, here the process is gone, and with it
                    // all access to the device. What the device may still
                    // write to is freed only now.
                    if let Some(device) = &service.grants.device {
                        device.quiet();
                    }
                    let old = {
                        let mut link = service.link.lock();
                        let same = link.instance.as_ref().is_some_and(|i| i.1 == pid);
                        if same { link.instance.take() } else { None }
                    };
                    // Programs are not as strict as `request`: any answer counts.
                    served = service.grants.public.is_some() && old.is_some_and(|i| i.0.has_answered());
                    if service.stopped() {
                        break;
                    }
                    log!("driver {} (pid {pid}) ended with code {code}", service.name);
                }
                Err(e) => log!("driver {} cannot start: {e:?}", service.name),
            }
            if served || service.answered.load(Relaxed) != before || sched::uptime_ms() - started > USEFUL_MS {
                useless = 0;
            } else {
                useless += 1;
                if useless >= MAX_USELESS_STARTS {
                    log!("driver {} keeps failing; giving up", service.name);
                    service.link.lock().stopped = true;
                    service.changed.wake_all();
                    break;
                }
            }
            sched::sleep_ms(20 * useless);
        }
    }
    sched::exit(0)
}

pub fn report() -> String {
    let services = SERVICES.lock().clone();
    let mut out = String::new();
    for s in services {
        let (pid, starts, stopped) = {
            let l = s.link.lock();
            (l.instance.as_ref().map_or(0, |i| i.1), l.starts, l.stopped)
        };
        let state = if stopped { "stopped" } else { "running" };
        let interrupts = s.interrupts.load(Relaxed);
        out += &format!("process {} {state} pid {pid} starts {starts} interrupts {interrupts}\n", s.name);
    }
    out
}

/// A disk whose driver is a process.
struct RemoteDisk {
    service: Arc<Service>,
    unit: u64,
    /// None for a CD drive: depends on the disc.
    sectors: Option<u64>,
}

/// Is the size in an answer to `INFO` one that can be counted in bytes?
fn has_sane_size(info: &Msg) -> bool {
    info.args[0] <= i64::MAX as u64 / SECTOR as u64
}

/// The disks that a block service offers, as (unit, disk).
pub fn disks(service: &Arc<Service>) -> Result<Vec<(u64, Arc<dyn BlockDevice>)>, Errno> {
    let mut out: Vec<(u64, Arc<dyn BlockDevice>)> = Vec::new();
    service.has_disks.store(true, Relaxed);
    for unit in 0..block::UNITS {
        let info = service.request(&Msg { op: block::INFO, args: [unit, 0, 0], ..Msg::default() }, has_sane_size)?;
        let sectors = (info.args[1] == 0).then_some(info.args[0]);
        if sectors != Some(0) {
            out.push((unit, Arc::new(RemoteDisk { service: service.clone(), unit, sectors })));
        }
    }
    Ok(out)
}

impl RemoteDisk {
    fn check(&self, sector: u64, len: usize) -> Result<(), Errno> {
        let end = sector.checked_add((len / SECTOR) as u64);
        if len % SECTOR != 0 || end.is_none_or(|e| self.sectors.is_some_and(|s| e > s)) {
            return Err(Errno::Invalid);
        }
        Ok(())
    }
}

impl BlockDevice for RemoteDisk {
    fn sectors(&self) -> u64 {
        self.sectors.unwrap_or_else(|| {
            let msg = Msg { op: block::INFO, args: [self.unit, 0, 0], ..Msg::default() };
            self.service.request(&msg, has_sane_size).map_or(0, |a| a.args[0])
        })
    }
    fn is_removable(&self) -> bool {
        self.sectors.is_none()
    }
    fn read(&self, mut sector: u64, buf: &mut [u8]) -> Result<(), Errno> {
        self.check(sector, buf.len())?;
        for part in buf.chunks_mut(MAX_MESSAGE) {
            let args = [self.unit, sector, (part.len() / SECTOR) as u64];
            let msg = Msg { op: block::READ, args, ..Msg::default() };
            let answer = self.service.request(&msg, |a| a.data.len() == part.len())?;
            part.copy_from_slice(&answer.data);
            sector += args[2];
        }
        Ok(())
    }
    fn write(&self, mut sector: u64, data: &[u8]) -> Result<(), Errno> {
        if self.is_removable() {
            return Err(Errno::Denied);
        }
        self.check(sector, data.len())?;
        for part in data.chunks(MAX_MESSAGE) {
            let args = [self.unit, sector, (part.len() / SECTOR) as u64];
            let msg = Msg { op: block::WRITE, args, data: part.to_vec(), ..Msg::default() };
            self.service.request(&msg, |a| a.args[0] == args[2])?;
            sector += args[2];
        }
        Ok(())
    }
    fn flush(&self) -> Result<(), Errno> {
        self.service.request(&Msg { op: block::FLUSH, args: [self.unit, 0, 0], ..Msg::default() }, |_| true).map(drop)
    }
}

/// A driver that never works must not be restarted forever.
pub fn self_test() {
    let s = Service::start("hopeless-test", "/bin/selftest", Grants { args: "exit 3".into(), ..Grants::default() }, 1000).expect("starting");
    assert!(disks(&s).is_err(), "a useless driver was believed");
    s.changed.wait_limited(FOREVER, false, || s.stopped().then_some(())).unwrap();
    s.stop();
}
