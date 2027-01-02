//! The network server: connects the network card with the programs that want to
//! use the network. The protocols are in the library net/, without any input or
//! output; what programs say to this server is in `abi::sockets`.
//!
//! It never waits for a program. Requests are answered at once, and news goes
//! into pipes, which are skipped when full. If the driver of the card ends, the
//! connections survive until the next one is there.
//!
//! It prints nothing: it runs all the time, and would write into the output of
//! whatever is on the console.
#![no_std]
#![no_main]
extern crate alloc;
mod card;
mod random;
mod test;

use alloc::{collections::BTreeMap, vec};
use card::Card;
use netstack::{SocketAddrV4, Stack};
use user::sockets::*;
use user::*;

entry!(main);

/// Each needs a descriptor, of which a process can have 64.
const MAX_SOCKETS: usize = 52;
const MAX_PER_PROGRAM: usize = 16;

struct Client {
    pid: u64,
    /// Writing end
    pipe: u64,
    /// It has a byte that the program has not reacted to yet.
    told: bool,
}

struct Server {
    stack: Stack,
    card: Card,
    clients: BTreeMap<u64, Client>,
}

fn main(args: &str) -> i64 {
    if !args.is_empty() {
        return test::main(args);
    }
    let Ok(requests) = listen(SERVER) else { return 1 };
    let mut s = Server { stack: Stack::new(random::source()), card: Card::new(), clients: BTreeMap::new() };
    let mut buf = vec![0; MAX_MESSAGE];
    loop {
        s.card.exchange(&mut s.stack);
        for id in s.stack.take_changed() {
            s.tell(id);
        }

        let now = uptime_ms();
        let next = [s.stack.next_event(), s.card.next_event()].into_iter().flatten().min();
        let wait = next.map_or(FOREVER, |t| t.saturating_sub(now));
        let mut items = vec![PollItem { fd: requests, ready: 0 }];
        items.extend(s.card.events().map(|fd| PollItem { fd, ready: 0 }));
        let first = items.len();
        items.extend(s.clients.values().map(|c| PollItem { fd: c.pipe, ready: 0 }));
        poll(&mut items, wait).unwrap();

        // Of programs that have ended, for example
        let ready = items[first..].iter().zip(s.clients.keys()).filter(|(i, _)| i.ready != 0);
        let gone: vec::Vec<u64> = ready.map(|(_, &id)| id).collect();
        gone.into_iter().for_each(|id| s.close(id));
        // Bounded, so that programs cannot keep us from the card.
        for _ in 0..32 {
            let mut m = message(0, [0; 3], &mut buf, 0);
            m.accept = 1;
            let Ok(token) = receive(requests, &mut m, 0) else { break };
            s.serve(&mut m, &mut buf);
            let _ = reply(requests, token, &m);
        }
    }
}

impl Server {
    /// Turns the request into its answer.
    fn serve(&mut self, m: &mut Message, buf: &mut [u8]) {
        let pipe = core::mem::replace(&mut m.handles[0], NO_HANDLE);
        let len = core::mem::take(&mut m.len) as usize;
        // `sender` comes from the kernel. This is the place to refuse a program
        // that may not use the network.
        let result = match m.op {
            STATUS => {
                buf[..Status::SIZE].copy_from_slice(&self.status().to_bytes());
                m.len = Status::SIZE as u64;
                Ok([0; 2])
            }
            CONNECT..=PING => self.open(m, pipe, &buf[..len]),
            _ => self.request(m, buf, len),
        };
        if pipe != NO_HANDLE && !matches!(m.op, CONNECT..=PING if result.is_ok()) {
            let _ = close(pipe);
        }
        (m.op, m.args) = match result {
            Ok([a, b]) => (0, [a, b, 0]),
            Err(e) => (e as u32, [0; 3]),
        };
    }

    /// Open a socket.
    fn open(&mut self, m: &Message, pipe: u64, data: &[u8]) -> Result<[u64; 2]> {
        // Finds out whether we can write to it. The byte does no harm.
        try_write(pipe, &[1]).map_err(|_| Errno::Invalid)?;
        let mine = self.clients.values().filter(|c| c.pid == m.sender).count();
        if mine >= MAX_PER_PROGRAM || self.clients.len() >= MAX_SOCKETS {
            return Err(Errno::Quota);
        }
        let (now, arg) = (uptime_ms(), m.args[0]);
        let address = address_from(arg);
        let (id, other) = match m.op {
            CONNECT => (self.stack.connect(address)?, 0),
            LISTEN => {
                let (id, port) = self.stack.listen(address)?;
                (id, address_to(SocketAddrV4::new(*address.ip(), port)))
            }
            ACCEPT => {
                self.client(arg, m.sender)?.told = false;
                let (id, from) = self.stack.accept(arg)?;
                (id, address_to(from))
            }
            UDP => {
                let (id, port) = self.stack.udp(u16::try_from(arg).map_err(|_| Errno::Invalid)?)?;
                (id, port as u64)
            }
            RESOLVE => (self.stack.resolve(now, core::str::from_utf8(data).map_err(|_| Errno::Invalid)?)?, 0),
            _ => (self.stack.ping(now, *address.ip())?, 0),
        };
        self.clients.insert(id, Client { pid: m.sender, pipe, told: false });
        Ok([id, other])
    }
    /// Programs can only refer to their own sockets.
    fn client(&mut self, id: u64, pid: u64) -> Result<&mut Client> {
        self.clients.get_mut(&id).filter(|c| c.pid == pid).ok_or(Errno::NotFound)
    }
    fn request(&mut self, m: &mut Message, buf: &mut [u8], len: usize) -> Result<[u64; 2]> {
        let id = m.args[0];
        self.client(id, m.sender)?.told = false;
        match m.op {
            SEND => self.stack.send(uptime_ms(), id, address_from(m.args[1]), &buf[..len]).map(|n| [n as u64, 0]),
            RECEIVE => {
                let most = m.args[1].min(buf.len() as u64) as usize;
                let (n, from) = self.stack.receive(id, &mut buf[..most])?;
                m.len = n as u64;
                Ok([0, from.map_or(0, address_to)])
            }
            FINISH => self.stack.finish(id).map(|()| [0; 2]),
            CLOSE => {
                self.close(id);
                Ok([0; 2])
            }
            _ => Err(Errno::Invalid),
        }
    }
    fn close(&mut self, id: u64) {
        if let Some(c) = self.clients.remove(&id) {
            let _ = close(c.pipe);
            self.stack.close(uptime_ms(), id);
        }
    }
    /// There is news for the program that has this socket.
    fn tell(&mut self, id: u64) {
        if let Some(c) = self.clients.get_mut(&id).filter(|c| !c.told) {
            c.told = true;
            let _ = try_write(c.pipe, &[1]); // if it is full, there is something to read
        }
    }
    fn status(&self) -> Status {
        let none = core::net::Ipv4Addr::UNSPECIFIED;
        let (mac, speed) = self.card.state();
        let mut s = Status { mac, speed, address: none, mask: none, gateway: none, dns: [none; 3] };
        if let Some(c) = self.stack.config() {
            (s.address, s.mask, s.gateway) = (c.address, c.mask, c.gateway.unwrap_or(none));
            s.dns.iter_mut().zip(&c.dns).for_each(|(to, &a)| *to = a);
        }
        s
    }
}
