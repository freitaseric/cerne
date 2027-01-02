//! What a device says about itself. None of it can be trusted.
use alloc::{vec, vec::Vec};

/// Class codes of interfaces
pub const HID: u8 = 3;
pub const HUB: u8 = 9;

pub struct Interface {
    pub number: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    /// Size of the report descriptor of a HID interface
    pub report_len: u16,
    pub endpoints: Vec<Endpoint>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Endpoint {
    /// Bit 7: to the computer
    pub address: u8,
    pub attributes: u8,
    pub packet: u16,
    pub interval: u8,
}

impl Endpoint {
    /// The number by which the controller knows it, 2 to 31
    pub fn id(&self) -> u8 {
        (self.address & 15) * 2 + (self.address >> 7)
    }
}

impl Interface {
    /// The endpoint on which the device reports by itself
    pub fn interrupt_in(&self) -> Option<Endpoint> {
        let fits = |e: &&Endpoint| {
            e.attributes & 3 == 3 && e.address & 0x80 != 0 && e.address & 15 != 0 && (1..=1024).contains(&e.packet)
        };
        self.endpoints.iter().find(fits).copied()
    }
}

/// The interfaces in a configuration descriptor, each in its first setting.
/// Stops at the first part that makes no sense.
pub fn interfaces(mut data: &[u8]) -> Vec<Interface> {
    let mut all: Vec<Interface> = vec![];
    let mut first_setting = false;
    while let Some(&len) = data.first() {
        if len < 2 || len as usize > data.len() {
            break;
        }
        let (d, rest) = data.split_at(len as usize);
        data = rest;
        let word = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        match (d[1], all.last_mut()) {
            (4, _) if d.len() >= 9 => {
                first_setting = d[3] == 0;
                if first_setting {
                    let [number, class, subclass, protocol] = [d[2], d[5], d[6], d[7]];
                    all.push(Interface { number, class, subclass, protocol, report_len: 0, endpoints: vec![] });
                }
            }
            (5, Some(i)) if d.len() >= 7 && first_setting => i.endpoints.push(Endpoint {
                address: d[2],
                attributes: d[3],
                packet: word(4) & 0x7FF,
                interval: d[6],
            }),
            (0x21, Some(i)) if d.len() >= 9 && first_setting && d[6] == 0x22 => i.report_len = word(7),
            _ => {}
        }
    }
    all
}

/// Packet size of endpoint 0, from byte 7 of the device descriptor
pub fn control_packet(speed: u8, byte: u8) -> Option<u16> {
    match (speed, byte) {
        (crate::LOW, 8) | (crate::FULL, 8 | 16 | 32 | 64) | (crate::HIGH, 64) => Some(byte as u16),
        (crate::SUPER.., 9) => Some(512),
        _ => None,
    }
}
