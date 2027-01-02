//! Hubs: more ports, reached through requests to the hub.
use crate::bus::{Error, Function, Host, Result};
use crate::xhci::PortStatus;
use alloc::{format, string::String, vec};
use usb::descriptor::{Interface, HUB};
use usb::{FULL, HIGH, LOW, SUPER};

// Requests, and whom they are for
const GET_STATUS: u8 = 0;
const CLEAR_FEATURE: u8 = 1;
const SET_FEATURE: u8 = 3;
const GET_DESCRIPTOR: u8 = 6;
const SET_DEPTH: u8 = 12;
const TO_HUB: u8 = 0x20;
const TO_PORT: u8 = 0x23;
// Features of ports
const RESET: u16 = 4;
const POWER: u16 = 8;
const WARM_RESET: u16 = 28;
/// The bits that tell of a change, and the features that clear them
const CHANGES: [(u16, u16); 5] = [(0, 16), (1, 17), (2, 18), (3, 19), (4, 20)];
const FAST_CHANGES: [(u16, u16); 6] = [(0, 16), (3, 19), (4, 20), (5, 29), (6, 25), (7, 26)];

impl Host {
    fn hub_is_fast(&mut self, slot: u8) -> bool {
        self.device(slot).place.speed >= SUPER
    }

    pub fn set_up_hub(&mut self, slot: u8, interfaces: &[Interface]) -> Result<String> {
        let changes = interfaces.iter().find(|i| i.class == HUB).and_then(Interface::interrupt_in).ok_or(Error::Nonsense)?;
        let (place, fast) = (self.device(slot).place, self.hub_is_fast(slot));
        if fast {
            self.control(slot, TO_HUB, SET_DEPTH, place.depth as u16, 0, &mut [])?;
        }
        let mut d = [0; 12];
        let kind = if fast { 0x2A00 } else { 0x2900 };
        if self.control(slot, 0x80 | TO_HUB, GET_DESCRIPTOR, kind, 0, &mut d)? < 7 {
            return Err(Error::Nonsense);
        }
        let (ports, think) = (d[2], if place.speed == HIGH { d[3] >> 5 & 3 } else { 0 });
        self.open(slot, vec![(changes, Function::Hub)], Some((ports, think)))?;
        for n in 1..=ports {
            self.control(slot, TO_PORT, SET_FEATURE, POWER, n as u16, &mut [])?;
        }
        self.pause((d[5] as u64 * 2).max(100));
        self.hub_is_ready(slot, ports);
        Ok(format!("hub with {ports} ports"))
    }

    /// Changes of the hub itself, such as of its power. Nothing to do but to clear
    /// them, which is features 0 and 1.
    pub fn acknowledge_hub(&mut self, slot: u8) -> Result<()> {
        let mut d = [0; 4];
        self.control(slot, 0x80 | TO_HUB, GET_STATUS, 0, 0, &mut d)?;
        for feature in (0..2).filter(|f| d[2] >> f & 1 != 0) {
            self.control(slot, TO_HUB, CLEAR_FEATURE, feature, 0, &mut [])?;
        }
        Ok(())
    }

    /// The state of a port. Its changes are acknowledged, or the hub would go on
    /// reporting them.
    pub fn hub_port_status(&mut self, slot: u8, n: u8) -> Result<PortStatus> {
        let mut d = [0; 4];
        if self.control(slot, 0x80 | TO_PORT, GET_STATUS, 0, n as u16, &mut d)? < 4 {
            return Err(Error::Nonsense);
        }
        let (state, changes) = (u16::from_le_bytes([d[0], d[1]]), u16::from_le_bytes([d[2], d[3]]));
        let fast = self.hub_is_fast(slot);
        for &(bit, feature) in if fast { &FAST_CHANGES[..] } else { &CHANGES } {
            if changes >> bit & 1 != 0 {
                self.control(slot, TO_PORT, CLEAR_FEATURE, feature, n as u16, &mut [])?;
            }
        }
        let speed = match state {
            _ if fast => SUPER,
            _ if state & 1 << 9 != 0 => LOW,
            _ if state & 1 << 10 != 0 => HIGH,
            _ => FULL,
        };
        let is = |bit: u16| state >> bit & 1 != 0;
        Ok(PortStatus { connected: is(0), enabled: is(1), resetting: is(4), reconnected: changes & 1 != 0, speed })
    }

    pub fn hub_reset_port(&mut self, slot: u8, n: u8) -> Result<()> {
        let fast = self.hub_is_fast(slot);
        // As with the controller's own ports
        let feature = if fast && !self.hub_port_status(slot, n)?.enabled { WARM_RESET } else { RESET };
        self.control(slot, TO_PORT, SET_FEATURE, feature, n as u16, &mut []).map(drop)
    }
}
