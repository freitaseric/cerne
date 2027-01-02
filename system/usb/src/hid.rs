//! Keyboards and mice.
use crate::bus::{Error, Function, Host, Pipe, Result, MAX_PIPES};
use alloc::{string::String, vec, vec::Vec};
use usb::descriptor::{Endpoint, Interface, HID};
use usb::input::{Input, Keyboard, Mouse};
use usb::report::Layout;
use user::uptime_ms;

const TO_INTERFACE: u8 = 0x21;
const SET_IDLE: u8 = 10;
const SET_PROTOCOL: u8 = 11;
/// Report descriptors are longer only if they are nonsense.
const LONGEST_DESCRIPTOR: u16 = 4096;

/// The packets of a report that is not complete yet
#[derive(Default)]
pub struct Packets(Vec<u8>);

impl Host {
    /// Returns what was found.
    pub fn set_up_hid(&mut self, slot: u8, interfaces: &[Interface]) -> Result<String> {
        let mut found: Vec<(Endpoint, Function)> = vec![];
        let mut names = vec![];
        for i in interfaces.iter().filter(|i| i.class == HID) {
            let Some(endpoint) = i.interrupt_in() else { continue };
            if found.len() == MAX_PIPES || found.iter().any(|f| f.0.id() == endpoint.id()) {
                continue;
            }
            let (function, name) = match (i.subclass, i.protocol) {
                (1, 1) => (Function::Keyboard(Keyboard::default()), "keyboard"),
                _ => {
                    let layout = self.report_layout(slot, i)?;
                    let name = if layout.is_some_and(|l| l.has_wheel()) { "mouse with wheel" } else { "mouse" };
                    let boot = (i.subclass, i.protocol) == (1, 2);
                    match layout.or(boot.then_some(Layout::BOOT)) {
                        Some(layout) => (Function::Mouse(Mouse::new(layout)), name),
                        None => continue,
                    }
                }
            };
            if i.subclass == 1 {
                // 0: the boot protocol. Some devices refuse, as they know no other.
                let complete = matches!(&function, Function::Mouse(m) if m.layout != Layout::BOOT);
                let _ = self.control(slot, TO_INTERFACE, SET_PROTOCOL, complete as u16, i.number as u16, &mut []);
            }
            // Report only what changes. Keys repeat by our own clock.
            let _ = self.control(slot, TO_INTERFACE, SET_IDLE, 0, i.number as u16, &mut []);
            found.push((endpoint, function));
            names.push(name);
        }
        if !found.is_empty() {
            self.open(slot, found, None)?;
        }
        Ok(names.join(", "))
    }

    /// Where an interface has the data of a mouse, if it is one
    fn report_layout(&mut self, slot: u8, i: &Interface) -> Result<Option<Layout>> {
        let mut data = vec![0; i.report_len.min(LONGEST_DESCRIPTOR) as usize];
        if data.is_empty() {
            return Ok(None);
        }
        match self.control(slot, 0x81, 6, 0x2200, i.number as u16, &mut data) {
            Ok(got) => Ok(Layout::parse(&data[..got])),
            Err(Error::Code(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl Pipe {
    /// A packet has arrived. A report ends with a short one, or when it is complete.
    pub fn received(&mut self, packet: &[u8], input: &mut Input) {
        let report = &mut self.packets.0;
        report.extend_from_slice(packet);
        let len = match &self.function {
            Function::Keyboard(_) => 8,
            Function::Mouse(m) => m.layout.len(report),
            Function::Hub => 0,
        };
        if packet.len() == self.endpoint.packet as usize && report.len() < len {
            return;
        }
        match &mut self.function {
            Function::Keyboard(k) => input.keyboard(k, report, uptime_ms()),
            Function::Mouse(m) => input.mouse(m, report),
            Function::Hub => {}
        }
        report.clear();
    }
}
