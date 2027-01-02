//! ARP: which station on the local network has an address, as in RFC 826.
use crate::{wire::*, Packet, Time};
use alloc::{collections::BTreeMap, vec, vec::Vec};
use core::net::Ipv4Addr;

const MAX_ENTRIES: usize = 64;
/// Packets that wait for one address
const MAX_WAITING: usize = 4;
const LIFETIME: Time = 5 * 60_000;
const RETRY: Time = 1000;
const TRIES: u32 = 4;

struct Entry {
    mac: Option<Mac>,
    /// When to forget it, or while `mac` is not known, when to ask again
    until: Time,
    tries: u32,
    waiting: Vec<Packet>,
}

#[derive(Default)]
pub struct Arp {
    entries: BTreeMap<Ipv4Addr, Entry>,
}

impl Arp {
    /// The station with this address. If it is not known yet, keeps the packet,
    /// which `learn` returns once it is.
    pub fn find(&mut self, now: Time, ip: Ipv4Addr, packet: Packet) -> Option<(Mac, Packet)> {
        if !self.entries.contains_key(&ip) {
            if self.entries.len() >= MAX_ENTRIES {
                let oldest = self.entries.iter().min_by_key(|(_, e)| e.until).map(|(&ip, _)| ip);
                oldest.map(|ip| self.entries.remove(&ip));
            }
            self.entries.insert(ip, Entry { mac: None, until: now, tries: 0, waiting: Vec::new() });
        }
        let e = self.entries.get_mut(&ip)?;
        if let Some(mac) = e.mac {
            return Some((mac, packet));
        }
        if e.waiting.len() == MAX_WAITING {
            e.waiting.remove(0);
        }
        e.waiting.push(packet);
        None
    }
    /// A station has said that it has this address. Only those that we want to
    /// send to are of interest, so others cannot fill the table.
    fn learn(&mut self, now: Time, ip: Ipv4Addr, mac: Mac) -> Vec<Packet> {
        let Some(e) = self.entries.get_mut(&ip) else { return Vec::new() };
        (e.mac, e.until) = (Some(mac), now + LIFETIME);
        core::mem::take(&mut e.waiting)
    }
    /// Returns packets that can be sent now: an answer, and those that have
    /// waited for this.
    pub fn input(&mut self, now: Time, frame: &[u8], my_mac: Mac, my_ip: Option<Ipv4Addr>) -> Option<Vec<Packet>> {
        let p = frame.get(ETHERNET..ETHERNET + 28)?;
        // For addresses of Ethernet and IPv4
        if p[..6] != [0, 1, 8, 0, 6, 4] {
            return None;
        }
        let (op, mac, from, to) = (be16(p, 6)?, *p[8..].first_chunk::<6>()?, address(p, 14)?, address(p, 24)?);
        if mac[0] & 1 != 0 || !is_host(from) || my_ip == Some(from) {
            return None;
        }
        let mut out = self.learn(now, from, mac);
        out.iter_mut().for_each(|p| write_ethernet(p, mac, my_mac, TYPE_IP));
        if op == 1 && my_ip == Some(to) {
            out.push(message(2, my_mac, to, mac, from));
        }
        Some(out)
    }
    /// Returns the questions that are due.
    pub fn poll(&mut self, now: Time, my_mac: Mac, my_ip: Ipv4Addr) -> Vec<Packet> {
        let mut out = Vec::new();
        self.entries.retain(|&ip, e| {
            if e.until > now {
                return true;
            }
            if e.mac.is_some() || e.tries == TRIES {
                return false;
            }
            (e.tries, e.until) = (e.tries + 1, now + RETRY);
            out.push(message(1, my_mac, my_ip, EVERYONE, ip));
            true
        });
        out
    }
    pub fn next_event(&self) -> Option<Time> {
        self.entries.values().map(|e| e.until).min()
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

fn message(op: u16, mac: Mac, ip: Ipv4Addr, to_mac: Mac, to: Ipv4Addr) -> Packet {
    let mut p = vec![0; ETHERNET + 28];
    write_ethernet(&mut p, to_mac, mac, TYPE_ARP);
    let a = &mut p[ETHERNET..];
    put(a, 0, &[0, 1, 8, 0, 6, 4]);
    put(a, 6, &op.to_be_bytes());
    put(a, 8, &mac);
    put(a, 14, &ip.octets());
    if op == 2 {
        put(a, 18, &to_mac);
    }
    put(a, 24, &to.octets());
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    const ME: Mac = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    const MY_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
    const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

    /// What QEMU's gateway sends when it looks for us
    const REQUEST: [u8; 42] = [
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x52, 0x55, 10, 0, 2, 2, 8, 6, 0, 1, 8, 0, 6, 4, 0, 1, 0x52, 0x55, 10, 0, 2, 2,
        10, 0, 2, 2, 0, 0, 0, 0, 0, 0, 10, 0, 2, 15,
    ];

    #[test]
    fn answers_only_for_itself() {
        let mut arp = Arp::default();
        let out = arp.input(0, &REQUEST, ME, Some(MY_IP)).unwrap();
        let mut expected = vec![0x52, 0x55, 10, 0, 2, 2, 0x52, 0x54, 0, 0x12, 0x34, 0x56, 8, 6, 0, 1, 8, 0, 6, 4, 0, 2];
        expected.extend([0x52, 0x54, 0, 0x12, 0x34, 0x56, 10, 0, 2, 15, 0x52, 0x55, 10, 0, 2, 2, 10, 0, 2, 2]);
        assert_eq!(out, [expected]);
        assert!(arp.entries.is_empty(), "nobody asked for it");
        assert!(arp.input(0, &REQUEST, ME, Some(GATEWAY)).is_none(), "an impostor");
        assert!(arp.input(0, &REQUEST, ME, None).unwrap().is_empty());
        assert!(arp.input(0, &REQUEST[..41], ME, Some(MY_IP)).is_none());
    }

    #[test]
    fn packets_wait_for_the_answer() {
        let mut arp = Arp::default();
        for i in 0..9 {
            assert!(arp.find(0, GATEWAY, vec![i; 60]).is_none());
        }
        assert_eq!(arp.poll(0, ME, MY_IP).len(), 1);
        assert!(arp.poll(999, ME, MY_IP).is_empty());
        assert_eq!(arp.poll(1000, ME, MY_IP)[0][..6], EVERYONE);
        let out = arp.input(1500, &REQUEST, ME, Some(MY_IP)).unwrap();
        assert_eq!(out.len(), MAX_WAITING + 1);
        assert_eq!(out[0][..15], [0x52, 0x55, 10, 0, 2, 2, 0x52, 0x54, 0, 0x12, 0x34, 0x56, 8, 0, 5]);
        assert!(arp.find(1600, GATEWAY, vec![0; 60]).is_some());
        arp.poll(1500 + LIFETIME, ME, MY_IP);
        assert!(arp.find(1500 + LIFETIME, GATEWAY, vec![0; 60]).is_none(), "should have expired");
    }

    #[test]
    fn has_limits() {
        let mut arp = Arp::default();
        for i in 0..1000 {
            arp.find(i, Ipv4Addr::from_bits(0x0A00_0100 + i as u32), vec![0; 60]);
        }
        assert_eq!(arp.entries.len(), MAX_ENTRIES);
        for i in 0..=TRIES as u64 {
            arp.poll(1000 + i * RETRY, ME, MY_IP);
        }
        assert!(arp.entries.is_empty(), "nobody has answered");
    }
}
