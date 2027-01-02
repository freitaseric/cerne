//! The formats of Ethernet, IPv4, UDP and ICMP.
use alloc::{vec, vec::Vec};
use core::net::{Ipv4Addr, SocketAddrV4};

pub type Mac = [u8; 6];
pub const EVERYONE: Mac = [0xFF; 6];
pub const ETHERNET: usize = 14;
/// Room for the headers of Ethernet and IPv4, at the start of every packet
pub const HEAD: usize = ETHERNET + 20;
/// Most that an IPv4 packet carries through Ethernet
pub const MTU: usize = 1500 - 20;

pub const TYPE_IP: u16 = 0x0800;
pub const TYPE_ARP: u16 = 0x0806;
pub const ICMP: u8 = 1;
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;

pub fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*b.get(at..)?.first_chunk()?))
}
pub fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?))
}
pub fn address(b: &[u8], at: usize) -> Option<Ipv4Addr> {
    be32(b, at).map(Ipv4Addr::from_bits)
}
pub fn put(to: &mut [u8], at: usize, bytes: &[u8]) {
    to[at..at + bytes.len()].copy_from_slice(bytes);
}

/// The checksum of the internet protocols, 0 for data that includes a correct
/// one. All parts but the last must have an even length.
pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u64;
    for part in parts {
        let (words, rest) = part.as_chunks::<4>();
        sum += words.iter().map(|&w| u32::from_be_bytes(w) as u64).sum::<u64>();
        let mut last = [0; 4];
        last[..rest.len()].copy_from_slice(rest);
        sum += u32::from_be_bytes(last) as u64;
    }
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}
/// The checksum of TCP and UDP, which includes the addresses
pub fn checksum_between(from: Ipv4Addr, to: Ipv4Addr, protocol: u8, data: &[u8]) -> u16 {
    let mut head = [0; 12];
    put(&mut head, 0, &from.octets());
    put(&mut head, 4, &to.octets());
    put(&mut head, 8, &[0, protocol]);
    put(&mut head, 10, &(data.len() as u16).to_be_bytes());
    checksum(&[&head, data])
}

/// Can this be the address of one computer?
pub fn is_host(a: Ipv4Addr) -> bool {
    !a.is_unspecified() && !a.is_broadcast() && !a.is_multicast() && a.octets()[0] < 240 && a.octets()[0] != 0
}

pub struct Ip<'a> {
    pub from: Ipv4Addr,
    pub to: Ipv4Addr,
    pub protocol: u8,
    pub data: &'a [u8],
}
/// None if the packet is damaged, or only a fragment.
pub fn parse_ip(p: &[u8]) -> Option<Ip<'_>> {
    let (first, len, fragment) = (*p.first()?, be16(p, 2)? as usize, be16(p, 6)?);
    let head = (first & 15) as usize * 4;
    let p = p.get(..len)?; // short frames are padded
    if first >> 4 != 4 || head < 20 || fragment & 0x3FFF != 0 || checksum(&[p.get(..head)?]) != 0 {
        return None;
    }
    Some(Ip { from: address(p, 12)?, to: address(p, 16)?, protocol: p[9], data: &p[head..] })
}
/// Fill in the IPv4 header of a packet with room for `HEAD`.
pub fn write_ip(p: &mut [u8], id: u16, protocol: u8, from: Ipv4Addr, to: Ipv4Addr) {
    let p = &mut p[ETHERNET..];
    let len = p.len() as u16;
    put(p, 0, &[0x45, 0]);
    put(p, 2, &len.to_be_bytes());
    put(p, 4, &id.to_be_bytes());
    put(p, 6, &[0, 0, 64, protocol, 0, 0]);
    put(p, 12, &from.octets());
    put(p, 16, &to.octets());
    let sum = checksum(&[&p[..20]]);
    put(p, 10, &sum.to_be_bytes());
}
pub fn write_ethernet(p: &mut [u8], to: Mac, from: Mac, kind: u16) {
    put(p, 0, &to);
    put(p, 6, &from);
    put(p, 12, &kind.to_be_bytes());
}

pub struct Datagram<'a> {
    pub from: SocketAddrV4,
    pub to: SocketAddrV4,
    pub data: &'a [u8],
}
pub fn parse_udp<'a>(ip: &Ip<'a>) -> Option<Datagram<'a>> {
    let p = ip.data.get(..be16(ip.data, 4)? as usize)?;
    let data = p.get(8..)?;
    // 0 means that the sender has not calculated it.
    if be16(p, 6)? != 0 && checksum_between(ip.from, ip.to, UDP, p) != 0 {
        return None;
    }
    Some(Datagram { from: SocketAddrV4::new(ip.from, be16(p, 0)?), to: SocketAddrV4::new(ip.to, be16(p, 2)?), data })
}
/// A packet that lacks only the header of Ethernet
pub fn udp(id: u16, from: SocketAddrV4, to: SocketAddrV4, data: &[u8]) -> Vec<u8> {
    let mut p = vec![0; HEAD + 8 + data.len()];
    let u = &mut p[HEAD..];
    put(u, 0, &from.port().to_be_bytes());
    put(u, 2, &to.port().to_be_bytes());
    put(u, 4, &(8 + data.len() as u16).to_be_bytes());
    put(u, 8, data);
    let sum = match checksum_between(*from.ip(), *to.ip(), UDP, u) {
        0 => 0xFFFF,
        sum => sum,
    };
    put(u, 6, &sum.to_be_bytes());
    write_ip(&mut p, id, UDP, *from.ip(), *to.ip());
    p
}

pub const ECHO_REPLY: u8 = 0;
pub const ECHO: u8 = 8;
/// `rest` is what follows the checksum.
pub fn icmp(id: u16, kind: u8, from: Ipv4Addr, to: Ipv4Addr, rest: &[u8]) -> Vec<u8> {
    let mut p = vec![0; HEAD + 4 + rest.len()];
    let m = &mut p[HEAD..];
    m[0] = kind;
    put(m, 4, rest);
    let sum = checksum(&[m]);
    put(m, 2, &sum.to_be_bytes());
    write_ip(&mut p, id, ICMP, from, to);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        // The example of RFC 1071, and an odd length
        assert_eq!(checksum(&[&[0x00, 0x01, 0xF2, 0x03, 0xF4, 0xF5, 0xF6, 0xF7]]), !0xDDF2);
        assert_eq!(checksum(&[&[1, 2], &[3]]), !0x0402);
        assert_eq!(checksum(&[&[0xFF; 65536]]), 0);
    }

    /// The header used as an example in many textbooks
    const HEADER: [u8; 20] = [
        0x45, 0, 0, 0x73, 0, 0, 0x40, 0, 0x40, 0x11, 0xB8, 0x61, 0xC0, 0xA8, 0, 1, 0xC0, 0xA8, 0, 0xC7,
    ];
    #[test]
    fn ip() {
        let mut p = HEADER.to_vec();
        p.resize(0x73 + 5, 0); // with padding at the end
        let ip = parse_ip(&p).unwrap();
        assert_eq!((ip.from, ip.to), (Ipv4Addr::new(192, 168, 0, 1), Ipv4Addr::new(192, 168, 0, 199)));
        assert_eq!((ip.protocol, ip.data.len()), (UDP, 0x73 - 20));
        assert!(parse_ip(&p[..0x72]).is_none(), "cut short");
        for i in 0..20 {
            let mut damaged = p.clone();
            damaged[i] ^= 4;
            assert!(parse_ip(&damaged).is_none(), "byte {i}");
        }
        // A fragment with a correct checksum
        put(&mut p, 6, &[0x20, 0, 0x40, 0x11, 0xD8, 0x61]);
        assert_eq!(checksum(&[&p[..20]]), 0);
        assert!(parse_ip(&p).is_none());
    }

    #[test]
    fn udp_and_icmp() {
        // A DNS query from 10.0.2.15 to 10.0.2.3, for a name with one letter
        let (from, to) = (SocketAddrV4::new([10, 0, 2, 15].into(), 0xC000), SocketAddrV4::new([10, 0, 2, 3].into(), 53));
        let data = [0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 0, 0, 1, 0, 1];
        let p = udp(7, from, to, &data);
        let expected = [0xC0, 0, 0, 53, 0, 27, 0x10, 0xDB];
        assert_eq!(p[HEAD..HEAD + 8], expected);
        let ip = parse_ip(&p[ETHERNET..]).unwrap();
        let u = parse_udp(&ip).unwrap();
        assert_eq!((u.from, u.to, u.data), (from, to, &data[..]));
        for i in 0..p.len() - HEAD {
            let mut damaged = p[HEAD..].to_vec();
            damaged[i] ^= 1;
            assert!(parse_udp(&Ip { data: &damaged, ..parse_ip(&p[ETHERNET..]).unwrap() }).is_none(), "byte {i}");
        }
        // The echo request of ping on Windows
        let mut rest = vec![0, 1, 0, 1];
        rest.extend(b"abcdefghijklmnopqrstuvwabcdefghi");
        let p = icmp(0, ECHO, *from.ip(), *to.ip(), &rest);
        assert_eq!(p[HEAD..HEAD + 8], [8, 0, 0x4D, 0x5A, 0, 1, 0, 1]);
    }
}
