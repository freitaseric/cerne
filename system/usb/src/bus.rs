//! The devices on the bus: finding them, setting them up, and talking to them.
use crate::hid::Packets;
use crate::xhci::*;
use alloc::{format, string::String, vec, vec::Vec};
use core::fmt;
use usb::descriptor::{self, Endpoint, Interface};
use usb::input::{Input, Keyboard, Mouse};
use usb::layout::{self, Place, Ring, Trb, RING_BYTES};
use usb::FULL;
use user::driver::{Dma, Registers};
use user::*;

#[derive(Clone, Copy)]
pub enum Error {
    /// Completion code of the controller
    Code(u8),
    TimedOut,
    NoMemory,
    Disconnected,
    /// The port does not work with this device.
    Port,
    TooManyHubs,
    /// It described itself wrongly.
    Nonsense,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Code(3) => "sends too much",
            Self::Code(4) => "does not answer",
            Self::Code(6) => "refuses a request",
            Self::Code(7 | 8) => "needs more than the controller has left",
            Self::Code(9) => "one device too many",
            Self::Code(n) => return write!(f, "error {n} of the controller"),
            Self::TimedOut => "takes too long to answer",
            Self::NoMemory => "no memory for it",
            Self::Disconnected => "is gone again",
            Self::Port => "the port has turned it off",
            Self::TooManyHubs => "too many hubs in a row",
            Self::Nonsense => "describes itself wrongly",
        })
    }
}
pub type Result<T> = core::result::Result<T, Error>;

const SUCCESS: u8 = 1;
const SHORT: u8 = 13;

/// How often a device that does not work is tried
const ATTEMPTS: u8 = 3;
/// One that has worked for so long gets all attempts again.
const USEFUL_MS: u64 = 10_000;
const COMMAND_MS: u64 = 5000;
const CONTROL_MS: u64 = 2000;

// What is where in the memory of a device: its context, its rings, and a buffer
// for each endpoint but the first
const RINGS: usize = 2048;
const BUFFERS: usize = 4096;
const BUFFER_BYTES: usize = 1024;
/// Endpoints of one device that are used, besides endpoint 0
pub const MAX_PIPES: usize = 4;

/// What belongs to an endpoint
pub enum Function {
    Hub,
    Keyboard(Keyboard),
    Mouse(Mouse),
}

/// An endpoint that delivers reports. One request is always under way.
pub struct Pipe {
    pub endpoint: Endpoint,
    ring: Ring,
    pub packets: Packets,
    pub function: Function,
}

#[derive(Clone, Copy, Default)]
pub struct Port {
    /// The slot of the device here
    device: Option<u8>,
    failures: u8,
}

pub struct Device {
    /// The hub it is connected to; None: the controller
    parent: Option<u8>,
    port: u8,
    /// All ports on the way, such as "1.4"
    path: String,
    pub place: Place,
    memory: Dma,
    control: Ring,
    pipes: Vec<Pipe>,
    /// If it is a hub
    pub ports: Vec<Port>,
    /// The hub has something to tell.
    changed: bool,
    broken: Option<Error>,
    since: u64,
}

pub struct Host {
    pub hc: Xhci,
    /// By slot number
    devices: Vec<Option<Device>>,
    ports: Vec<Port>,
    ports_changed: bool,
    /// Memory of devices that are gone. It can only be used again, not returned.
    spare: Vec<Dma>,
    pub input: Input,
}

/// What `Host::wait` waits for
pub enum Wanted {
    /// The end of the command at this address
    Command(u64),
    /// Any event of endpoint 0 of the device in this slot
    Control(u8),
    /// Anything that `Host::work` has to look at
    Work,
    /// Only the time
    Nothing,
}

/// (slot, endpoint, completion code, bytes not transferred)
fn transfer(e: &Trb) -> (u8, u8, u8, usize) {
    ((e[3] >> 24) as u8, (e[3] >> 16 & 31) as u8, (e[2] >> 24) as u8, e[2] as usize & 0xFF_FFFF)
}

impl Host {
    pub fn new(r: Registers) -> Self {
        // First, so that no key stays down while the controller is reset
        let input = Input::new();
        let hc = Xhci::new(r);
        println!("usb: controller with {} ports", hc.ports.len());
        let ports = vec![Port::default(); hc.ports.len()];
        let devices = (0..256).map(|_| None).collect();
        Self { hc, devices, ports, ports_changed: true, spare: vec![], input }
    }

    /// Handle events until the wanted one comes, which is returned, or the time is
    /// up. Requests to one device must not stop the others, so this never does
    /// anything that waits; it leaves that to `work`.
    pub fn wait(&mut self, wanted: Wanted, timeout_ms: u64) -> Option<Trb> {
        let end = uptime_ms().saturating_add(timeout_ms);
        loop {
            self.hc.acknowledge();
            while let Some(e) = self.hc.event() {
                let kind = e[3] >> 10 & 63;
                let found = match wanted {
                    Wanted::Command(at) => kind == COMMAND_DONE && e[0] as u64 | (e[1] as u64) << 32 == at,
                    Wanted::Control(slot) => kind == TRANSFER && matches!(transfer(&e), (s, 1, ..) if s == slot),
                    _ => false,
                };
                if found {
                    return Some(e);
                }
                match kind {
                    PORT_CHANGED => self.ports_changed = true,
                    TRANSFER => self.transferred(&e),
                    _ => {}
                }
            }
            let now = uptime_ms();
            self.input.tick(now);
            self.send_input();
            if now >= end || matches!(wanted, Wanted::Work) && self.has_work() {
                return None;
            }
            // The time limit makes a lost interrupt harmless.
            let until = self.input.due().unwrap_or(end).min(end).min(now + 500);
            let _ = wait_interrupt(DRIVER_FD, until.saturating_sub(now));
        }
    }
    pub fn pause(&mut self, ms: u64) {
        self.wait(Wanted::Nothing, ms);
    }

    fn send_input(&mut self) {
        for e in self.input.events.drain(..) {
            // Dropped when nobody reads them
            let _ = try_write(DRIVER_EVENTS_FD, &e.to_bytes());
        }
    }

    /// A pipe has delivered something, or failed.
    fn transferred(&mut self, e: &Trb) {
        let (slot, id, code, missing) = transfer(e);
        let Some(d) = &mut self.devices[slot as usize] else { return };
        let Some(n) = d.pipes.iter().position(|p| p.endpoint.id() == id) else { return };
        if !matches!(code, SUCCESS | SHORT) {
            d.broken = Some(Error::Code(code));
            return;
        }
        let pipe = &mut d.pipes[n];
        if matches!(pipe.function, Function::Hub) {
            d.changed = true; // `work` listens again when it has looked at the hub
            return;
        }
        let mut data = [0; BUFFER_BYTES];
        let packet = pipe.endpoint.packet as usize;
        let data = &mut data[..packet.saturating_sub(missing)];
        d.memory.load(BUFFERS + n * BUFFER_BYTES, data);
        pipe.received(data, &mut self.input);
        self.send_input();
        self.listen(slot, n);
    }

    /// Ask for the next report of a pipe.
    fn listen(&mut self, slot: u8, n: usize) {
        let d = self.device(slot);
        let to = d.memory.address(BUFFERS + n * BUFFER_BYTES);
        let pipe = &mut d.pipes[n];
        // Each packet ends a request: bits 2 and 5 ask for an event in any case.
        let trb = [to as u32, (to >> 32) as u32, pipe.endpoint.packet as u32, NORMAL | 1 << 2 | 1 << 5];
        push(&mut pipe.ring, &d.memory, trb);
        let id = pipe.endpoint.id();
        self.hc.notify(slot, id);
    }

    /// The device in a slot. It stays there until `remove`.
    pub fn device(&mut self, slot: u8) -> &mut Device {
        self.devices[slot as usize].as_mut().expect("an empty slot")
    }
    fn port(&mut self, parent: Option<u8>, n: u8) -> &mut Port {
        let ports = match parent {
            None => &mut self.ports,
            Some(hub) => &mut self.device(hub).ports,
        };
        &mut ports[n as usize - 1]
    }

    fn has_work(&self) -> bool {
        self.ports_changed || self.devices.iter().flatten().any(|d| d.changed || d.broken.is_some())
    }
    /// Look at all ports where something has happened.
    pub fn work(&mut self) {
        while self.has_work() {
            if core::mem::take(&mut self.ports_changed) {
                for n in 1..=self.ports.len() as u8 {
                    let _ = self.check_port(None, n); // only hubs can fail here
                }
            }
            for slot in 1..=255 {
                let Some(d) = &mut self.devices[slot as usize] else { continue };
                if core::mem::take(&mut d.changed) && d.broken.is_none() {
                    let ports = d.ports.len() as u8;
                    let mut looked = self.acknowledge_hub(slot);
                    for n in 1..=ports {
                        looked = looked.and_then(|_| self.check_port(Some(slot), n));
                    }
                    match looked {
                        Ok(()) => self.listen(slot, 0),
                        Err(e) => self.device(slot).broken = Some(e),
                    }
                }
                let d = self.device(slot);
                if let Some(e) = d.broken {
                    let (parent, port) = (d.parent, d.port);
                    self.fail(slot, e);
                    if let Err(e) = self.check_port(parent, port) {
                        self.device(parent.unwrap()).broken = Some(e);
                    }
                }
            }
        }
    }

    /// Bring what we know about a port up to date: remove the device that is gone,
    /// set up the one that is there. Fails only if the hub does.
    fn check_port(&mut self, parent: Option<u8>, n: u8) -> Result<()> {
        // A contact that never settles has to wait for the next event.
        for _ in 0..20 {
            let s = self.port_status(parent, n)?;
            let port = self.port(parent, n);
            if s.reconnected || !s.connected {
                port.failures = 0;
            }
            if let Some(slot) = port.device {
                if !s.connected || s.reconnected {
                    self.remove(slot);
                } else if s.enabled {
                    return Ok(());
                } else {
                    self.fail(slot, Error::Port);
                }
            }
            if !s.connected || self.port(parent, n).failures >= ATTEMPTS {
                return Ok(());
            }
            self.pause(100);
            let s = self.port_status(parent, n)?;
            if s.reconnected || !s.connected {
                continue;
            }
            if let Err(e) = self.attach(parent, n) {
                println!("usb: {}: {e}", self.path(parent, n));
                self.port(parent, n).failures += 1;
            }
        }
        Ok(())
    }

    fn port_status(&mut self, parent: Option<u8>, n: u8) -> Result<PortStatus> {
        match parent {
            None => Ok(self.hc.port_status(n)),
            Some(hub) => self.hub_port_status(hub, n),
        }
    }
    fn path(&mut self, parent: Option<u8>, n: u8) -> String {
        parent.map_or(format!("{n}"), |hub| format!("{}.{n}", self.device(hub).path))
    }

    /// Returns the speed of the device that has been reset.
    fn reset_port(&mut self, parent: Option<u8>, n: u8) -> Result<u8> {
        match parent {
            None => self.hc.reset_port(n),
            Some(hub) => self.hub_reset_port(hub, n)?,
        }
        for _ in 0..80 {
            self.pause(10);
            let s = self.port_status(parent, n)?;
            if s.resetting {
                continue;
            }
            if !s.connected {
                return Err(Error::Disconnected);
            }
            if s.enabled {
                self.pause(10); // the device may need it
                return Ok(s.speed);
            }
        }
        Err(Error::Port)
    }

    /// Set up the device at a port.
    fn attach(&mut self, parent: Option<u8>, n: u8) -> Result<()> {
        let speed = self.reset_port(parent, n)?;
        let place = match parent {
            None => Place::root(n, speed),
            Some(hub) => self.device(hub).place.behind(hub, n, speed).ok_or(Error::TooManyHubs)?,
        };
        let path = self.path(parent, n);
        let memory = self.spare.pop().map_or_else(|| Dma::new(1 + MAX_PIPES * BUFFER_BYTES / 4096), Ok);
        let memory = memory.map_err(|_| Error::NoMemory)?;
        memory.store(0, &[0; 4096]);
        let slot_type = self.hc.ports[place.root_port as usize - 1].slot_type;
        let slot = match self.command([0, 0, 0, ENABLE_SLOT | slot_type << 16]) {
            Ok(slot) => slot,
            Err(e) => {
                self.spare.push(memory);
                return Err(e);
            }
        };
        self.hc.set_device(slot, memory.address(0));
        let (control, since) = (Ring::new(RINGS), uptime_ms());
        let (pipes, ports) = (vec![], vec![]);
        let device = Device { parent, port: n, path, place, memory, control, pipes, ports, changed: false, broken: None, since };
        self.devices[slot as usize] = Some(device);
        self.port(parent, n).device = Some(slot);
        self.set_up(slot).inspect_err(|_| self.remove(slot))
    }

    /// Give a device its address, and see what it is.
    fn set_up(&mut self, slot: u8) -> Result<()> {
        let d = self.device(slot);
        let speed = d.place.speed;
        let ring = d.control.position(d.memory.address(RINGS));
        let context = d.place.context(1, None);
        // At full speed, 8 is right for the first 8 bytes in any case.
        let first = match speed {
            0..=usb::LOW => 8,
            usb::HIGH => 64,
            _ => 512,
        };
        let at = self.hc.input(&context, &[(1, layout::endpoint(layout::CONTROL, first, 0, ring))]);
        self.command([at as u32, (at >> 32) as u32, 0, ADDRESS_DEVICE | (slot as u32) << 24])?;
        self.pause(10);

        let mut d = [0; 18];
        self.descriptor(slot, 0x100, &mut d[..8])?;
        let packet = descriptor::control_packet(speed, d[7]).ok_or(Error::Nonsense)?;
        if speed == FULL && packet != first {
            let at = self.hc.input(&[], &[(1, layout::endpoint(layout::CONTROL, packet, 0, ring))]);
            self.command([at as u32, (at >> 32) as u32, 0, EVALUATE_CONTEXT | (slot as u32) << 24])?;
        }
        self.descriptor(slot, 0x100, &mut d)?;
        let model = format!("{:02x}{:02x}:{:02x}{:02x}", d[9], d[8], d[11], d[10]);

        let mut head = [0; 9];
        self.descriptor(slot, 0x200, &mut head)?;
        let mut all = vec![0; u16::from_le_bytes([head[2], head[3]]).clamp(9, 4096) as usize];
        let got = self.control(slot, 0x80, 6, 0x200, 0, &mut all)?; // may be less than announced
        let interfaces = descriptor::interfaces(&all[..got]);
        let is = |class| interfaces.iter().any(|i: &Interface| i.class == class);
        let what = if is(descriptor::HUB) {
            self.control(slot, 0x00, 9, head[5] as u16, 0, &mut [])?;
            self.set_up_hub(slot, &interfaces)?
        } else if is(descriptor::HID) {
            self.control(slot, 0x00, 9, head[5] as u16, 0, &mut [])?;
            self.set_up_hid(slot, &interfaces)?
        } else {
            String::new()
        };
        let what = if what.is_empty() { "nothing that is supported" } else { &what };
        println!("usb: {}: {what} ({model})", self.device(slot).path);
        Ok(())
    }

    /// Make the controller serve endpoints of a device. `hub` is for `Place::context`.
    pub fn open(&mut self, slot: u8, endpoints: Vec<(Endpoint, Function)>, hub: Option<(u8, u8)>) -> Result<()> {
        let d = self.device(slot);
        let (mut pipes, mut contexts) = (vec![], vec![]);
        for (n, (endpoint, function)) in endpoints.into_iter().enumerate() {
            let ring = Ring::new(RINGS + (n + 1) * RING_BYTES);
            let interval = layout::interval(d.place.speed, endpoint.interval);
            let position = ring.position(d.memory.address(ring.at));
            contexts.push((endpoint.id(), layout::endpoint(layout::INTERRUPT_IN, endpoint.packet, interval, position)));
            pipes.push(Pipe { endpoint, ring, packets: Packets::default(), function });
        }
        let last = contexts.iter().map(|c| c.0).max().unwrap_or(1);
        let context = d.place.context(last, hub);
        d.pipes = pipes;
        let at = self.hc.input(&context, &contexts);
        self.command([at as u32, (at >> 32) as u32, 0, CONFIGURE_ENDPOINTS | (slot as u32) << 24])?;
        if hub.is_none() {
            (0..contexts.len()).for_each(|n| self.listen(slot, n));
        }
        Ok(())
    }
    /// Have `work` look at all ports of a new hub.
    pub fn hub_is_ready(&mut self, slot: u8, ports: u8) {
        let d = self.device(slot);
        d.ports = vec![Port::default(); ports as usize];
        d.changed = true;
    }

    /// Remove a device that does not work.
    fn fail(&mut self, slot: u8, e: Error) {
        let d = self.device(slot);
        let (parent, n) = (d.parent, d.port);
        let worked = uptime_ms() - d.since > USEFUL_MS;
        println!("usb: {}: {e}", d.path);
        self.remove(slot);
        let port = self.port(parent, n);
        port.failures = if worked { 1 } else { port.failures + 1 };
    }

    /// Forget a device and everything behind it.
    fn remove(&mut self, slot: u8) {
        let ports = core::mem::take(&mut self.device(slot).ports);
        for child in ports.iter().filter_map(|p| p.device) {
            self.device(child).parent = None; // its port is gone already
            self.remove(child);
        }
        let Some(d) = self.devices[slot as usize].take() else { return };
        for pipe in d.pipes {
            match pipe.function {
                Function::Keyboard(k) => self.input.remove_keyboard(k),
                Function::Mouse(m) => self.input.remove_mouse(m),
                Function::Hub => {}
            }
        }
        self.send_input();
        println!("usb: {} removed", d.path);
        // It may be the child of a hub that is being removed.
        let ports = match d.parent {
            Some(hub) => &mut self.device(hub).ports,
            None => &mut self.ports,
        };
        ports.iter_mut().filter(|p| p.device == Some(slot)).for_each(|p| p.device = None);
        let done = self.command([0, 0, 0, DISABLE_SLOT | (slot as u32) << 24]);
        self.hc.set_device(slot, 0);
        // Otherwise the controller might still use it.
        if done.is_ok() {
            self.spare.push(d.memory);
        }
    }

    /// Returns the slot that the command was about.
    fn command(&mut self, trb: Trb) -> Result<u8> {
        let at = self.hc.command(trb);
        let Some(e) = self.wait(Wanted::Command(at), COMMAND_MS) else {
            self.hc.abort_command();
            return Err(Error::TimedOut);
        };
        match (e[2] >> 24) as u8 {
            SUCCESS => Ok((e[3] >> 24) as u8),
            code => Err(Error::Code(code)),
        }
    }

    /// A request to endpoint 0 (chapter 9 of the USB specification). Reads if there
    /// is room in `data`; returns how much came.
    pub fn control(&mut self, slot: u8, kind: u8, request: u8, value: u16, index: u16, data: &mut [u8]) -> Result<usize> {
        let buffer = self.hc.memory.address(BUFFER);
        let Self { hc, devices, .. } = self;
        let d = devices[slot as usize].as_mut().expect("an empty slot");
        let mut add = |trb| push(&mut d.control, &d.memory, trb);
        let (reads, len) = (!data.is_empty() as u32, data.len() as u32);
        // Bit 6: the parameters are the data. Bit 16: to the computer.
        add([
            kind as u32 | (request as u32) << 8 | (value as u32) << 16,
            index as u32 | len << 16,
            8,
            SETUP | 1 << 6 | (3 * reads) << 16,
        ]);
        if reads != 0 {
            add([buffer as u32, (buffer >> 32) as u32, len, DATA | 1 << 2 | 1 << 16]);
        }
        let last = add([0, 0, 0, STATUS_STAGE | 1 << 5 | (1 - reads) << 16]);
        hc.notify(slot, 1);

        let (mut got, end) = (data.len(), uptime_ms() + CONTROL_MS);
        let problem = loop {
            let left = end.saturating_sub(uptime_ms());
            let Some(e) = self.wait(Wanted::Control(slot), left) else { break Error::TimedOut };
            let (_, _, code, missing) = transfer(&e);
            match code {
                SUCCESS if e[0] == last as u32 => {
                    self.hc.memory.load(BUFFER, &mut data[..got]);
                    return Ok(got);
                }
                SUCCESS => {}
                SHORT => got = data.len().saturating_sub(missing),
                _ => break Error::Code(code),
            }
        };
        // Make the endpoint usable again: many devices refuse some request.
        let stop = if matches!(problem, Error::TimedOut) { STOP_ENDPOINT } else { RESET_ENDPOINT };
        let endpoint = (slot as u32) << 24 | 1 << 16;
        let _ = self.command([0, 0, 0, stop | endpoint]);
        let d = self.device(slot);
        let next = d.control.position(d.memory.address(RINGS));
        let _ = self.command([next as u32, (next >> 32) as u32, 0, SET_DEQUEUE | endpoint]);
        Err(problem)
    }
    /// Read a whole descriptor of the device.
    fn descriptor(&mut self, slot: u8, which: u16, data: &mut [u8]) -> Result<()> {
        let got = self.control(slot, 0x80, 6, which, 0, data)?;
        if got == data.len() && data[1] as u16 == which >> 8 { Ok(()) } else { Err(Error::Nonsense) }
    }
}
