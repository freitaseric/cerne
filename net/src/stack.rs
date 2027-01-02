//! Puts the protocols together: where packets go, and the sockets of programs.
//!
//! Every call returns at once. What cannot be done yet fails with `Busy`, and
//! `take_changed` names the sockets for which it is worth trying again.
use crate::{arp::Arp, dhcp::{self, Config, Dhcp}, dns, tcp::{self, Connection, Segment}, wire::*, Id, Packet, Random, Result, Time};
use abi::Errno;
use alloc::{collections::{BTreeMap, BTreeSet, VecDeque}, vec, vec::Vec};
use core::net::{Ipv4Addr, SocketAddrV4};

/// All connections, including those that programs have closed already
const MAX_CONNECTIONS: usize = 128;
/// Connections that a listener has not accepted yet
const BACKLOG: usize = 16;
/// Frames that wait for the card. TCP adds none to more than this; others are
/// dropped at twice as many.
const MAX_OUT: usize = 64;
/// Datagrams that a socket keeps until its program reads them
const MAX_DATAGRAMS: usize = 64;
/// Most contents of a datagram
const MAX_DATAGRAM: usize = MTU - 8;
/// Packets handled in one call, so that two local programs cannot keep us in it
const MAX_ROUNDS: usize = 256;
/// Most data in a segment through Ethernet, and within this computer
const MSS: usize = MTU - 20;
const LOCAL_MSS: usize = 16 << 10;
/// Ports from here on are for those who do not choose one.
const EPHEMERAL: u16 = 0xC000;

enum Socket {
    /// For a program, or for a listener that has not given it to one yet
    Tcp { c: Connection, listener: Option<Id> },
    Listener(SocketAddrV4),
    Udp { port: u16, datagrams: VecDeque<(SocketAddrV4, Vec<u8>)> },
    Query(dns::Query),
    /// When it was sent, and how long the answer took
    Ping { to: Ipv4Addr, id: [u8; 4], sent: Time, took: Option<Time> },
}
use Socket::*;

pub struct Stack {
    random: Random,
    mac: Mac,
    link: bool,
    arp: Arp,
    dhcp: Dhcp,
    cache: dns::Cache,
    sockets: BTreeMap<Id, Socket>,
    next_id: Id,
    /// The connection that sent last; the next one is the first to go on.
    turn: Id,
    changed: BTreeSet<Id>,
    out: VecDeque<Packet>,
    /// Packets from this computer to itself, with room for a header of Ethernet
    local: VecDeque<Packet>,
    packet_id: u16,
    /// `poll` has stopped before everything was done.
    unfinished: bool,
}

impl Stack {
    pub fn new(mut random: Random) -> Self {
        Self {
            packet_id: random() as u16,
            random,
            mac: [0; 6],
            link: false,
            arp: Arp::default(),
            dhcp: Dhcp::new(),
            cache: dns::Cache::default(),
            sockets: BTreeMap::new(),
            next_id: 1,
            turn: 0,
            changed: BTreeSet::new(),
            out: VecDeque::new(),
            local: VecDeque::new(),
            unfinished: false,
        }
    }

    // --- The card

    /// Tell whether there is a link, and through which card. The address and the
    /// connections survive if the same card comes back.
    pub fn set_link(&mut self, now: Time, mac: [u8; 6], up: bool) {
        if mac != self.mac {
            let before = self.address();
            self.mac = mac;
            self.link = false;
            self.dhcp.reset();
            self.address_changed(before);
        }
        if up != self.link {
            self.link = up;
            self.out.clear();
            self.arp.clear();
            if up { self.dhcp.link_up(now) } else { self.dhcp.link_down() }
        }
    }
    /// The address and the like, once a server has told us
    pub fn config(&self) -> Option<&Config> {
        self.dhcp.config()
    }
    fn address(&self) -> Option<Ipv4Addr> {
        self.config().map(|c| c.address)
    }
    /// The next frame for the card
    pub fn transmit(&mut self) -> Option<Vec<u8>> {
        self.out.pop_front()
    }
    /// A frame from the card. Call `poll` afterwards.
    pub fn receive_frame(&mut self, now: Time, frame: &[u8]) {
        let Some(&to) = frame.first_chunk::<6>() else { return };
        if !self.link || to != self.mac && to != EVERYONE {
            return;
        }
        match be16(frame, 12) {
            Some(TYPE_ARP) => {
                let ready = self.arp.input(now, frame, self.mac, self.address());
                ready.into_iter().flatten().for_each(|p| self.queue(p));
            }
            Some(TYPE_IP) => {
                let Some(ip) = parse_ip(&frame[ETHERNET..]) else { return };
                // Nobody out there has our address, or one for use within a computer.
                let odd = !is_host(ip.from) || ip.from.is_loopback() || ip.to.is_loopback() || Some(ip.from) == self.address();
                if !odd {
                    self.input(now, &ip, false);
                }
            }
            _ => {}
        }
    }

    // --- Time

    /// Do whatever is due, and prepare frames for `transmit`. Call this after
    /// everything else, and when `next_event` has come. If there were frames,
    /// call it again after they have left: there may be more.
    pub fn poll(&mut self, now: Time) {
        let before = self.address();
        if let Some(m) = self.dhcp.poll(now, self.mac, &mut self.random) {
            let (from, to) = (SocketAddrV4::new(m.from, dhcp::CLIENT_PORT), SocketAddrV4::new(m.to, dhcp::SERVER_PORT));
            let p = udp(self.new_id(), from, to, &m.data);
            self.route(now, m.to, p);
        }
        if before != self.address() {
            self.address_changed(before);
        }
        if let Some(address) = self.address().filter(|_| self.link) {
            self.arp.poll(now, self.mac, address).into_iter().for_each(|p| self.queue(p));
        }

        let servers = self.config().map_or(Vec::new(), |c| c.dns.clone());
        let mut questions = Vec::new();
        for (&id, s) in &mut self.sockets {
            match s {
                Tcp { c, .. } => c.poll(now),
                Query(q) if q.next_event().is_some() => {
                    questions.extend(q.poll(now, &servers, &mut self.random).map(|(to, data)| (q.port, to, data)));
                    if q.next_event().is_none() {
                        self.changed.insert(id);
                    }
                }
                _ => {}
            }
        }
        for (port, to, data) in questions {
            let _ = self.send_datagram(now, port, SocketAddrV4::new(to, dns::PORT), &data);
        }

        self.unfinished = true;
        for _ in 0..MAX_ROUNDS {
            if let Some(p) = self.local.pop_front() {
                if let Some(ip) = parse_ip(&p[ETHERNET..]) {
                    self.input(now, &ip, true);
                }
            } else if !self.send_segment(now) {
                self.unfinished = false;
                break;
            }
        }
        self.sockets.retain(|&id, s| {
            let Tcp { c, listener } = s else { return true };
            if core::mem::take(&mut c.changed) {
                // A listener hears of a connection that waits to be accepted.
                self.changed.insert(listener.unwrap_or(id));
            }
            !(c.is_closed() && (c.orphan || listener.is_some()))
        });
    }
    /// When `poll` has to be called again, if nothing happens before
    pub fn next_event(&self) -> Option<Time> {
        if self.unfinished {
            return Some(0);
        }
        let sockets = self.sockets.values().filter_map(|s| match s {
            Tcp { c, .. } => c.next_event(),
            Query(q) => q.next_event(),
            _ => None,
        });
        let arp = self.arp.next_event().filter(|_| self.link && self.address().is_some());
        sockets.chain(self.dhcp.next_event()).chain(arp).min()
    }
    /// The sockets for which something has happened since the last call
    pub fn take_changed(&mut self) -> BTreeSet<Id> {
        core::mem::take(&mut self.changed)
    }
    /// Connections cannot go on with another address.
    fn address_changed(&mut self, before: Option<Ipv4Addr>) {
        self.arp.clear();
        self.cache.clear(); // names can mean something else in another network
        for s in self.sockets.values_mut() {
            if let Tcp { c, .. } = s {
                if Some(*c.local.ip()) == before {
                    c.fail(Errno::Unreachable);
                }
            }
        }
    }

    // --- Packets that leave

    fn new_id(&mut self) -> u16 {
        self.packet_id = self.packet_id.wrapping_add(1);
        self.packet_id
    }
    fn queue(&mut self, p: Packet) {
        if self.link && self.out.len() < 2 * MAX_OUT {
            self.out.push_back(p);
        }
    }
    /// The station that takes packets to `to`: itself, or the gateway
    fn next_hop(&self, to: Ipv4Addr) -> Option<Ipv4Addr> {
        let c = self.config()?;
        let near = (to.to_bits() ^ c.address.to_bits()) & c.mask.to_bits() == 0;
        if near { Some(to) } else { c.gateway }
    }
    /// Our address for packets to `to`. `Unreachable` if we cannot send there.
    fn source(&self, to: Ipv4Addr) -> Result<Ipv4Addr> {
        if to.is_loopback() {
            return Ok(Ipv4Addr::LOCALHOST);
        }
        if !is_host(to) {
            return Err(Errno::Invalid);
        }
        self.next_hop(to).and(self.address()).ok_or(Errno::Unreachable)
    }
    /// Send a packet that lacks only the header of Ethernet.
    fn route(&mut self, now: Time, to: Ipv4Addr, mut p: Packet) {
        if to.is_loopback() || Some(to) == self.address() {
            if self.local.len() < 2 * MAX_OUT {
                self.local.push_back(p);
            }
        } else if to.is_broadcast() {
            write_ethernet(&mut p, EVERYONE, self.mac, TYPE_IP);
            self.queue(p);
        } else if let Some((mac, mut p)) = self.next_hop(to).and_then(|next| self.arp.find(now, next, p)) {
            write_ethernet(&mut p, mac, self.mac, TYPE_IP);
            self.queue(p);
        }
    }
    /// Send a segment that lacks the headers of IPv4 and Ethernet.
    fn route_segment(&mut self, now: Time, from: SocketAddrV4, to: SocketAddrV4, mut p: Packet) {
        write_ip(&mut p, self.new_id(), TCP, *from.ip(), *to.ip());
        self.route(now, *to.ip(), p);
    }
    fn send_datagram(&mut self, now: Time, port: u16, to: SocketAddrV4, data: &[u8]) -> Result<()> {
        if data.len() > MAX_DATAGRAM {
            return Err(Errno::TooBig);
        }
        let from = SocketAddrV4::new(self.source(*to.ip())?, port);
        let p = udp(self.new_id(), from, to, data);
        self.route(now, *to.ip(), p);
        Ok(())
    }
    /// One segment, from the next connection that has something to send
    fn send_segment(&mut self, now: Time) -> bool {
        if self.out.len() >= MAX_OUT {
            return false;
        }
        let after = self.turn + 1;
        for range in [after..Id::MAX, 0..after] {
            for (&id, s) in self.sockets.range_mut(range) {
                let Tcp { c, .. } = s else { continue };
                if let Some(p) = c.output(now) {
                    let (from, to) = (c.local, c.remote);
                    self.turn = id;
                    self.route_segment(now, from, to, p);
                    return true;
                }
            }
        }
        false
    }

    // --- Packets that arrive

    fn input(&mut self, now: Time, ip: &Ip, local: bool) {
        let mine = local || Some(ip.to) == self.address();
        match ip.protocol {
            UDP => {
                let Some(u) = parse_udp(ip) else { return };
                if !local && u.to.port() == dhcp::CLIENT_PORT {
                    let before = self.address();
                    self.dhcp.input(now, self.mac, u.data);
                    if before != self.address() {
                        self.address_changed(before);
                    }
                } else if mine {
                    self.input_datagram(now, &u);
                }
            }
            TCP if mine => {
                if let Some(s) = Segment::parse(ip) {
                    self.input_segment(now, &s, local);
                }
            }
            ICMP if mine && checksum(&[ip.data]) == 0 => self.input_icmp(now, ip),
            _ => {}
        }
    }
    fn input_icmp(&mut self, now: Time, ip: &Ip) {
        let Some(rest) = ip.data.get(4..) else { return };
        match (ip.data[0], ip.data[1]) {
            (ECHO, 0) => {
                let p = icmp(self.new_id(), ECHO_REPLY, ip.to, ip.from, rest);
                self.route(now, ip.from, p);
            }
            (ECHO_REPLY, 0) => {
                for (&socket, s) in &mut self.sockets {
                    if let Ping { to, id, sent, took: took @ None } = s {
                        if *to == ip.from && rest.starts_with(id) {
                            *took = Some(now - *sent);
                            self.changed.insert(socket);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    fn input_datagram(&mut self, now: Time, u: &Datagram) {
        for (&id, s) in &mut self.sockets {
            match s {
                Query(q) if q.port == u.to.port() && u.from.port() == dns::PORT => {
                    q.input(now, *u.from.ip(), u.data, &mut self.cache);
                }
                Udp { port, datagrams } if *port == u.to.port() => {
                    if datagrams.len() < MAX_DATAGRAMS {
                        datagrams.push_back((u.from, u.data.to_vec()));
                    }
                }
                _ => continue,
            }
            self.changed.insert(id);
        }
    }
    fn input_segment(&mut self, now: Time, s: &Segment, local: bool) {
        let found = self.sockets.values_mut().find_map(|x| match x {
            Tcp { c, .. } if c.local == s.to && c.remote == s.from && !c.is_closed() => Some(c),
            _ => None,
        });
        let answer = if let Some(c) = found {
            c.input(now, s)
        } else if s.flags & (tcp::SYN | tcp::ACK | tcp::RST) == tcp::SYN && self.new_connection(s, local) {
            None
        } else {
            tcp::reset(s)
        };
        if let Some(p) = answer {
            self.route_segment(now, s.to, s.from, p);
        }
    }
    /// Someone asks for a connection. False if nobody listens.
    fn new_connection(&mut self, s: &Segment, local: bool) -> bool {
        let listener = self.sockets.iter().find_map(|(&id, x)| match x {
            Listener(at) if at.port() == s.to.port() && (at.ip().is_unspecified() || at.ip() == s.to.ip()) => Some(id),
            _ => None,
        });
        let Some(listener) = listener else { return false };
        let waiting = self.sockets.iter().filter_map(|(&id, x)| match x {
            Tcp { c, listener: Some(l) } if *l == listener => Some((id, c.is_open())),
            _ => None,
        });
        let waiting: Vec<_> = waiting.collect();
        if waiting.len() >= BACKLOG {
            // Those who never finish the handshake must not keep others out.
            match waiting.iter().find(|(_, open)| !open) {
                Some((id, _)) => self.sockets.remove(id),
                None => return true, // they will ask again
            };
        }
        if self.make_room().is_ok() {
            let c = Connection::answer(s, (self.random)(), if local { LOCAL_MSS } else { MSS });
            self.add(Tcp { c, listener: Some(listener) });
        }
        true
    }

    // --- Sockets

    fn add(&mut self, s: Socket) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        self.sockets.insert(id, s);
        id
    }
    /// For one more connection
    fn make_room(&mut self) -> Result<()> {
        let all = || self.sockets.iter().filter_map(|(&id, s)| if let Tcp { c, .. } = s { Some((id, c)) } else { None });
        if all().count() < MAX_CONNECTIONS {
            return Ok(());
        }
        // No program waits for the orphans. First one that is over, then the oldest.
        let id = all().filter(|(_, c)| c.orphan).min_by_key(|(id, c)| (!c.is_waiting(), *id)).map(|(id, _)| id);
        self.sockets.remove(&id.ok_or(Errno::Quota)?);
        Ok(())
    }
    /// A port that `is_free`, chosen so that others cannot guess it
    fn free_port(&mut self, is_free: impl Fn(&Self, u16) -> bool) -> Result<u16> {
        for _ in 0..1000 {
            let port = (self.random)() as u16 | EPHEMERAL;
            if is_free(self, port) {
                return Ok(port);
            }
        }
        Err(Errno::Quota)
    }
    fn listens(&self, port: u16) -> bool {
        self.sockets.values().any(|s| matches!(s, Listener(at) if at.port() == port))
    }

    /// Ask for a connection. It is open once `send` no longer fails with `Busy`,
    /// which can be tried with no data.
    pub fn connect(&mut self, to: SocketAddrV4) -> Result<Id> {
        let from = self.source(*to.ip())?;
        if to.port() == 0 {
            return Err(Errno::Invalid);
        }
        self.make_room()?;
        let port = self.free_port(|me, port| {
            // The other end can be here, too, and may outlive this one.
            let from = SocketAddrV4::new(from, port);
            let used = |s: &Socket| matches!(s, Tcp { c, .. } if [(from, to), (to, from)].contains(&(c.local, c.remote)));
            !me.listens(port) && !me.sockets.values().any(used)
        })?;
        let mss = if from.is_loopback() || from == *to.ip() { LOCAL_MSS } else { MSS };
        let c = Connection::connect(SocketAddrV4::new(from, port), to, (self.random)(), mss);
        Ok(self.add(Tcp { c, listener: None }))
    }
    /// Wait for connections to one of our addresses, or to all of them (0.0.0.0).
    /// Port 0 stands for any; returns which one it is.
    pub fn listen(&mut self, at: SocketAddrV4) -> Result<(Id, u16)> {
        let port = match at.port() {
            0 => self.free_port(|me, port| !me.listens(port))?,
            port if self.listens(port) => return Err(Errno::Exists),
            port => port,
        };
        Ok((self.add(Listener(SocketAddrV4::new(*at.ip(), port))), port))
    }
    /// The oldest connection that is open, and who is at the other end
    pub fn accept(&mut self, listener: Id) -> Result<(Id, SocketAddrV4)> {
        if !matches!(self.sockets.get(&listener), Some(Listener(_))) {
            return Err(Errno::Invalid);
        }
        for (&id, s) in &mut self.sockets {
            if let Tcp { c, listener: l } = s {
                if *l == Some(listener) && c.is_open() {
                    *l = None;
                    return Ok((id, c.remote));
                }
            }
        }
        Err(Errno::Busy)
    }
    /// A socket for datagrams to this port, or to any free one if it is 0
    pub fn udp(&mut self, port: u16) -> Result<(Id, u16)> {
        let used = |me: &Self, port: u16| me.sockets.values().any(|s| matches!(s, Udp { port: p, .. } if *p == port));
        let port = match port {
            0 => self.free_port(|me, port| !used(me, port))?,
            dhcp::CLIENT_PORT => return Err(Errno::Denied),
            port if used(self, port) => return Err(Errno::Exists),
            port => port,
        };
        Ok((self.add(Udp { port, datagrams: VecDeque::new() }), port))
    }
    /// Look for the addresses of a name. `receive` returns them, 4 bytes each.
    pub fn resolve(&mut self, now: Time, name: &str) -> Result<Id> {
        let q = dns::Query::new(now, name, &self.cache)?;
        if q.result.is_err() && self.address().is_none() {
            return Err(Errno::Unreachable);
        }
        Ok(self.add(Query(q)))
    }
    /// Send an echo request. `receive` returns how many milliseconds the answer
    /// took, as 8 bytes, little-endian.
    pub fn ping(&mut self, now: Time, to: Ipv4Addr) -> Result<Id> {
        let (from, id) = (self.source(to)?, (self.random)().to_be_bytes());
        let p = icmp(self.new_id(), ECHO, from, to, &id);
        self.route(now, to, p);
        Ok(self.add(Ping { to, id, sent: now, took: None }))
    }

    /// Returns how many bytes it has taken, which for connections can be less
    /// than all. `to` is for datagrams.
    pub fn send(&mut self, now: Time, id: Id, to: SocketAddrV4, data: &[u8]) -> Result<usize> {
        match self.sockets.get_mut(&id).ok_or(Errno::NotFound)? {
            Tcp { c, .. } => c.send(data),
            &mut Udp { port, .. } => self.send_datagram(now, port, to, data).map(|()| data.len()),
            _ => Err(Errno::Invalid),
        }
    }
    /// Returns the number of bytes, and for datagrams, who has sent them. 0 bytes
    /// of a connection are its end.
    pub fn receive(&mut self, id: Id, out: &mut [u8]) -> Result<(usize, Option<SocketAddrV4>)> {
        let data = match self.sockets.get_mut(&id).ok_or(Errno::NotFound)? {
            Tcp { c, .. } => return Ok((c.receive(out)?, None)),
            Udp { datagrams, .. } => {
                let (from, data) = datagrams.pop_front().ok_or(Errno::Busy)?;
                let n = data.len().min(out.len());
                out[..n].copy_from_slice(&data[..n]);
                return Ok((n, Some(from)));
            }
            Query(q) => q.result.clone()?.iter().flat_map(|a| a.octets()).collect(),
            Ping { took, .. } => took.ok_or(Errno::Busy)?.to_le_bytes().to_vec(),
            Listener(_) => return Err(Errno::Invalid),
        };
        out.get_mut(..data.len()).ok_or(Errno::TooBig)?.copy_from_slice(&data);
        Ok((data.len(), None))
    }
    /// Nothing more will be sent on this connection.
    pub fn finish(&mut self, id: Id) -> Result<()> {
        match self.sockets.get_mut(&id).ok_or(Errno::NotFound)? {
            Tcp { c, .. } => c.finish(),
            _ => Err(Errno::Invalid),
        }
    }
    /// The program does not need the socket any more. What it has sent still
    /// arrives.
    pub fn close(&mut self, now: Time, id: Id) {
        let mut all = vec![id];
        if let Some(Listener(_)) = self.sockets.get(&id) {
            let waiting = self.sockets.iter().filter(|(_, s)| matches!(s, Tcp { listener: Some(l), .. } if *l == id));
            all.extend(waiting.map(|(&id, _)| id));
        }
        for id in all {
            match self.sockets.get_mut(&id) {
                Some(Tcp { c, .. }) => {
                    let (from, to, last) = (c.local, c.remote, c.close(now));
                    if let Some(p) = last {
                        self.route_segment(now, from, to, p);
                    }
                }
                _ => drop(self.sockets.remove(&id)),
            }
        }
    }
}
