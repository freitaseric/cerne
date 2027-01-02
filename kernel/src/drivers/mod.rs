//! The driver model.
//!
//! Buses describe hardware as `DeviceInfo`. Drivers say what they match and, in
//! `probe`, claim the resources they need and register `Device`s that the rest
//! of the kernel uses without knowing the hardware. Matching works in either
//! order: a new driver is offered all unbound devices, and a new device is
//! offered to all drivers.
mod clock;
mod graphics;
mod ide;
mod input;
pub mod partition;
pub mod pci;
mod ps2;
pub mod service;
pub mod serial;
mod table;
mod virtual_devices;

use crate::arch::interrupts;
use crate::sync::{Mutex, SpinLock, WaitQueue};
use abi::Errno;
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use core::fmt;
use core::ops::Range;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub const SECTOR: usize = 512;

/// A disk. `buf.len()` is a multiple of SECTOR. These calls may sleep.
pub trait BlockDevice: Send + Sync {
    fn sectors(&self) -> u64;
    fn read(&self, sector: u64, buf: &mut [u8]) -> Result<(), Errno>;
    fn write(&self, sector: u64, data: &[u8]) -> Result<(), Errno>;
    /// A drive whose medium can be changed. Its size is 0 while it is empty.
    fn is_removable(&self) -> bool {
        false
    }
    /// Return once all earlier writes would survive a power cut.
    fn flush(&self) -> Result<(), Errno>;
}
/// A byte stream. `read` may sleep until there is something to return.
pub trait CharDevice: Send + Sync {
    fn read(&self, buf: &mut [u8]) -> Result<usize, Errno>;
    fn write(&self, data: &[u8]) -> Result<usize, Errno>;
    /// For polling, as in `fs::Node`
    fn queue(&self) -> Option<&WaitQueue> {
        None
    }
    fn is_ready(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub enum Device {
    Block(Arc<dyn BlockDevice>),
    Char(Arc<dyn CharDevice>),
}

#[derive(Clone, Debug)]
pub enum DeviceId {
    /// Fixed hardware or a software device, known by name.
    Platform(&'static str),
    Pci { address: pci::Address, vendor: u16, device: u16, class: u8, subclass: u8, interface: u8 },
}

#[derive(Clone)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub location: String,
    /// Port-mapped base addresses, 0 where absent.
    pub bars: [u16; 6],
    /// Memory-mapped base addresses, 0 where absent or above 4 GiB.
    pub memory: [u64; 6],
    /// Interrupt line set up by the firmware, 0 if none.
    pub irq: u8,
}

impl fmt::Display for DeviceInfo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.id {
            DeviceId::Platform(name) => write!(f, "{} {name}", self.location),
            DeviceId::Pci { vendor, device, class, subclass, .. } => {
                write!(f, "{} {vendor:04x}:{device:04x} class {class:02x}{subclass:02x}", self.location)
            }
        }
    }
}

pub trait Driver: Send + Sync {
    fn name(&self) -> &'static str;
    fn matches(&self, info: &DeviceInfo) -> bool;
    /// Take over the hardware. On an error, everything obtained through `ctx`
    /// is released again.
    fn probe(&self, info: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno>;
}

/// What a driver asks the kernel for while it sets up a device.
pub struct Probe {
    owner: &'static str,
    ports: Vec<Range<u16>>,
    irqs: Vec<(u8, Box<dyn Fn() + Send + Sync>)>,
    devices: Vec<(String, Device)>,
}

/// Every port range in use, and by which driver.
static PORTS: SpinLock<Vec<(Range<u16>, &'static str)>> = SpinLock::new(Vec::new());

impl Probe {
    /// Exclusive use of a range of I/O ports. Do this before touching them.
    pub fn claim_ports(&mut self, range: Range<u16>) -> Result<(), Errno> {
        let mut ports = PORTS.lock();
        if ports.iter().any(|(r, _)| r.start < range.end && range.start < r.end) {
            return Err(Errno::Busy);
        }
        ports.push((range.clone(), self.owner));
        self.ports.push(range);
        Ok(())
    }
    /// Takes effect if the probe succeeds.
    pub fn on_interrupt(&mut self, irq: u8, handler: impl Fn() + Send + Sync + 'static) {
        self.irqs.push((irq, Box::new(handler)));
    }
    /// Publish a device, visible as /dev/<name>.
    pub fn add_device(&mut self, name: &str, device: Device) {
        self.devices.push((name.into(), device));
    }
    /// Publish the disks of a block service, or stop it if it does not work.
    /// They are called disk0, disk1... and cdrom, cdrom1...
    pub fn add_disks(&mut self, service: &Arc<service::Service>) -> Result<(), Errno> {
        for (unit, disk) in service::disks(service).inspect_err(|_| service.stop())? {
            // Starting from its unit, the first number that is free
            let names = |prefix, first| (first..).map(move |n| format!("{prefix}{n}"));
            let is_free = |name: &String| device(name).is_none() && self.devices.iter().all(|d| d.0 != *name);
            let name = if disk.is_removable() {
                // The first one is plain "cdrom", which programs look for.
                core::iter::once("cdrom".into()).chain(names("cdrom", 1)).find(is_free)
            } else {
                names("disk", unit).find(is_free)
            };
            let name = name.unwrap();
            if !disk.is_removable() {
                crate::log!("{name}: {} MiB", (disk.sectors() * SECTOR as u64) >> 20);
            }
            self.add_device(&name, Device::Block(disk));
        }
        Ok(())
    }
}

struct Bound {
    info: DeviceInfo,
    driver: Option<&'static str>,
}
struct Registry {
    drivers: Vec<&'static dyn Driver>,
    hardware: Vec<Bound>,
}
static REGISTRY: Mutex<Registry> = Mutex::new(Registry { drivers: Vec::new(), hardware: Vec::new() });
static DEVICES: SpinLock<Vec<(String, Device)>> = SpinLock::new(Vec::new());

fn try_bind(driver: &'static dyn Driver, b: &mut Bound) {
    if b.driver.is_some() || !driver.matches(&b.info) {
        return;
    }
    let mut ctx = Probe { owner: driver.name(), ports: Vec::new(), irqs: Vec::new(), devices: Vec::new() };
    match driver.probe(&b.info, &mut ctx) {
        Ok(()) => {
            b.driver = Some(driver.name());
            crate::log!("driver {} bound to {}", driver.name(), b.info);
            DEVICES.lock().append(&mut ctx.devices);
            for (irq, handler) in ctx.irqs {
                interrupts::register(irq, handler);
            }
        }
        Err(e) => {
            crate::log!("driver {} failed on {}: {e:?}", driver.name(), b.info);
            PORTS.lock().retain(|(r, _)| !ctx.ports.contains(r));
        }
    }
}

pub fn register_driver(driver: &'static dyn Driver) {
    let mut r = REGISTRY.lock();
    r.hardware.iter_mut().for_each(|b| try_bind(driver, b));
    r.drivers.push(driver);
}
pub fn add_hardware(info: DeviceInfo) {
    let mut r = REGISTRY.lock();
    let mut b = Bound { info, driver: None };
    r.drivers.iter().for_each(|d| try_bind(*d, &mut b));
    r.hardware.push(b);
}

pub fn device(name: &str) -> Option<Device> {
    DEVICES.lock().iter().find(|d| d.0 == name).map(|d| d.1.clone())
}
pub fn devices() -> Vec<(String, Device)> {
    DEVICES.lock().clone()
}

static TEST_MODE: AtomicBool = AtomicBool::new(false);
fn test_mode() -> bool {
    TEST_MODE.load(Relaxed)
}
/// How long a disk driver may take for a request
fn disk_timeout_ms() -> u64 {
    // In test mode drivers hang on request. A sleeping disk needs several
    // seconds to spin up.
    if test_mode() { 1_500 } else { 15_000 }
}

/// With `test`, drivers that run as processes crash when a test asks for it.
pub fn init(test: bool) {
    TEST_MODE.store(test, Relaxed);
    interrupts::enable_messages().expect("mapping the local APIC");
    for name in ["serial", "virtual", "clock", "ps2"] {
        add_hardware(DeviceInfo { id: DeviceId::Platform(name), location: "platform".into(), bars: [0; 6], memory: [0; 6], irq: 0 });
    }
    pci::scan(add_hardware);
    register_driver(&serial::SerialDriver);
    register_driver(&virtual_devices::VirtualDriver);
    register_driver(&graphics::BochsDriver);
    register_driver(&clock::ClockDriver);
    register_driver(&ide::IdeDriver);
    register_driver(&ps2::Ps2Driver);
    table::DRIVERS.iter().for_each(|d| register_driver(d));
    if test {
        register_driver(&table::EDU);
    }
}

pub fn report() -> String {
    let mut out = String::new();
    for b in &REGISTRY.lock().hardware {
        out += &format!("{} -> {}\n", b.info, b.driver.unwrap_or("no driver"));
    }
    let ports = PORTS.lock().clone();
    for (r, owner) in ports {
        out += &format!("ports {:#06x}..{:#06x} {owner}\n", r.start, r.end);
    }
    out + &service::report()
}

/// Checks that resource conflicts are refused and that a failed probe leaves
/// nothing behind. Run by the test suite.
pub fn self_test() {
    service::self_test();
    large_reads();
    struct Greedy;
    impl Driver for Greedy {
        fn name(&self) -> &'static str {
            "greedy-test"
        }
        fn matches(&self, info: &DeviceInfo) -> bool {
            matches!(info.id, DeviceId::Platform("greedy-test"))
        }
        fn probe(&self, _: &DeviceInfo, ctx: &mut Probe) -> Result<(), Errno> {
            ctx.claim_ports(0x5000..0x5008)?;
            ctx.add_device("greedy", Device::Char(Arc::new(virtual_devices::Null)));
            ctx.claim_ports(serial::PORTS.start + 2..serial::PORTS.end + 2) // taken
        }
    }
    register_driver(&Greedy);
    add_hardware(DeviceInfo { id: DeviceId::Platform("greedy-test"), location: "test".into(), bars: [0; 6], memory: [0; 6], irq: 0 });
    assert!(device("greedy").is_none(), "failed probe left a device behind");
    assert!(PORTS.lock().iter().all(|p| p.1 != "greedy-test"), "failed probe kept its ports");
}

/// Programs read one page at a time. Drivers have to get longer requests right, too.
fn large_reads() {
    for (name, device) in devices() {
        let Device::Block(disk) = device else { continue };
        let len = (disk.sectors() as usize).saturating_sub(1).min(256) * SECTOR;
        let (mut large, mut small) = (vec![0; len], vec![0; len]);
        if disk.is_removable() || disk.read(1, &mut large).is_err() {
            continue;
        }
        for (i, part) in small.chunks_mut(SECTOR * 3).enumerate() {
            disk.read(1 + 3 * i as u64, part).expect("reading again");
        }
        assert!(large == small, "{name}: the length of a request changes what is read");
    }
}
