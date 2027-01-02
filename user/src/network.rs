//! Connections to other computers, through the server of system/net.
//!
//! Every wait has a time limit, after which the call fails with `TimedOut` and
//! can be repeated. With a limit of 0, nothing waits. To wait for a socket and
//! for something else, such as a window, give its `events_fd` to `poll`; when it
//! is ready, call `read` or the like with a limit of 0 until it is `TimedOut`.
//!
//! Dropping a socket closes it.
use crate::*;
use abi::sockets::*;
use alloc::{rc::Rc, vec, vec::Vec};
pub use abi::sockets::Status;
pub use core::net::{Ipv4Addr, SocketAddrV4};

/// A connection to the server. It ends with that server: another one that is
/// started later knows nothing of our sockets.
struct Server(u64);

impl Server {
    fn connect() -> Result<Rc<Self>> {
        connect(SERVER).map(|fd| Rc::new(Self(fd))).map_err(|e| if e == Errno::NotFound { Errno::Unreachable } else { e })
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = close(self.0);
    }
}

/// What all kinds of sockets have in common
struct Socket {
    server: Rc<Server>,
    id: u64,
    /// Gets a byte when it is worth trying again
    events: u64,
}

/// Send a request and return the answer's numbers and the length of its data.
fn ask(server: &Server, op: u32, args: [u64; 2], pipe: u64, data: &mut [u8], len: usize) -> Result<([u64; 3], usize)> {
    let mut m = message(op, [args[0], args[1], 0], data, len);
    m.handles[0] = pipe;
    // The kernel keeps only so many requests. The server answers quickly.
    while let Err(e) = call(server.0, &mut m, FOREVER) {
        if e != Errno::Busy {
            return Err(e);
        }
        sleep_ms(1);
    }
    match m.op {
        0 => Ok((m.args, m.len as usize)),
        e => Err(Errno::from_raw(e as i64).unwrap_or(Errno::Invalid)),
    }
}

impl Socket {
    /// Returns the second number of the answer, too.
    fn open(server: Rc<Server>, op: u32, arg: u64, text: &str) -> Result<(Self, u64)> {
        let (events, writer) = pipe()?;
        let mut s = Self { server, id: 0, events }; // closes the pipe if the request fails
        let result = ask(&s.server, op, [arg, 0], writer, &mut Vec::from(text), text.len());
        close(writer)?;
        let ([id, other, _], _) = result?;
        s.id = id;
        Ok((s, other))
    }
    fn ask(&self, op: u32, arg: u64, data: &mut [u8], len: usize) -> Result<([u64; 3], usize)> {
        ask(&self.server, op, [self.id, arg], NO_HANDLE, data, len)
    }
    /// Try until it is no longer `Busy`.
    fn wait<R>(&self, timeout_ms: u64, mut attempt: impl FnMut() -> Result<R>) -> Result<R> {
        let end = uptime_ms().saturating_add(timeout_ms);
        loop {
            let result = attempt();
            if !matches!(result, Err(Errno::Busy)) {
                return result;
            }
            // Later than the attempt, so that no news is thrown away unseen
            if poll(&mut [PollItem { fd: self.events, ready: 0 }], end.saturating_sub(uptime_ms()))? == 0 {
                return Err(Errno::TimedOut);
            }
            if read(self.events, &mut [0; 64])? == 0 {
                return Err(Errno::PeerGone); // the server has ended
            }
        }
    }
    /// Returns the number of bytes and the sender.
    fn receive(&self, out: &mut [u8], timeout_ms: u64) -> Result<(usize, SocketAddrV4)> {
        let most = out.len().min(MAX_MESSAGE);
        self.wait(timeout_ms, || {
            let (args, len) = self.ask(RECEIVE, most as u64, &mut out[..most], 0)?;
            Ok((len, address_from(args[1])))
        })
    }
}
impl Drop for Socket {
    fn drop(&mut self) {
        if self.id != 0 {
            let _ = self.ask(CLOSE, 0, &mut [], 0);
        }
        let _ = close(self.events);
    }
}

pub struct TcpStream(Socket);

impl TcpStream {
    pub fn connect(to: SocketAddrV4, timeout_ms: u64) -> Result<Self> {
        let stream = Self::start(to)?;
        stream.wait_open(timeout_ms)?;
        Ok(stream)
    }
    /// Begin to connect. `wait_open` tells when it is done.
    pub fn start(to: SocketAddrV4) -> Result<Self> {
        Ok(Self(Socket::open(Server::connect()?, CONNECT, address_to(to), "")?.0))
    }
    pub fn wait_open(&self, timeout_ms: u64) -> Result<()> {
        self.0.wait(timeout_ms, || self.0.ask(SEND, 0, &mut [], 0)).map(drop)
    }
    /// Returns as soon as there is something; 0 is the end.
    pub fn read(&self, out: &mut [u8], timeout_ms: u64) -> Result<usize> {
        self.0.receive(out, timeout_ms).map(|r| r.0)
    }
    /// Returns how much was taken, at least one byte.
    pub fn write(&self, data: &[u8], timeout_ms: u64) -> Result<usize> {
        let data = &data[..data.len().min(MAX_MESSAGE)];
        let mut copy = Vec::from(data);
        self.0.wait(timeout_ms, || self.0.ask(SEND, 0, &mut copy, data.len())).map(|(args, _)| args[0] as usize)
    }
    /// The limit is for each piece that is taken, not for all of it.
    pub fn write_all(&self, mut data: &[u8], timeout_ms: u64) -> Result<()> {
        while !data.is_empty() {
            data = &data[self.write(data, timeout_ms)?..];
        }
        Ok(())
    }
    /// Tell the other side that nothing more will come.
    pub fn finish(&self) -> Result<()> {
        self.0.ask(FINISH, 0, &mut [], 0).map(drop)
    }
    pub fn events_fd(&self) -> u64 {
        self.0.events
    }
}

pub struct TcpListener {
    socket: Socket,
    /// Where it listens, with the port that was chosen
    pub address: SocketAddrV4,
}

impl TcpListener {
    /// 0.0.0.0 stands for all addresses of this computer, 127.0.0.1 for programs
    /// on it, and port 0 for any that is free.
    pub fn bind(at: SocketAddrV4) -> Result<Self> {
        let (socket, address) = Socket::open(Server::connect()?, LISTEN, address_to(at), "")?;
        Ok(Self { socket, address: address_from(address) })
    }
    pub fn accept(&self, timeout_ms: u64) -> Result<(TcpStream, SocketAddrV4)> {
        self.socket.wait(timeout_ms, || {
            let (stream, from) = Socket::open(self.socket.server.clone(), ACCEPT, self.socket.id, "")?;
            Ok((TcpStream(stream), address_from(from)))
        })
    }
    pub fn events_fd(&self) -> u64 {
        self.socket.events
    }
}

pub struct UdpSocket {
    socket: Socket,
    pub port: u16,
}

impl UdpSocket {
    /// Port 0 stands for any that is free.
    pub fn bind(port: u16) -> Result<Self> {
        let (socket, port) = Socket::open(Server::connect()?, UDP, port as u64, "")?;
        Ok(Self { socket, port: port as u16 })
    }
    /// Fails with `TooBig` above 1472 bytes. Datagrams can get lost.
    pub fn send_to(&self, data: &[u8], to: SocketAddrV4) -> Result<()> {
        self.socket.ask(SEND, address_to(to), &mut Vec::from(data), data.len()).map(drop)
    }
    /// What does not fit into `out` is lost.
    pub fn receive_from(&self, out: &mut [u8], timeout_ms: u64) -> Result<(usize, SocketAddrV4)> {
        self.socket.receive(out, timeout_ms)
    }
    pub fn events_fd(&self) -> u64 {
        self.socket.events
    }
}

/// The search for the addresses of a name, for programs that do not want to wait
pub struct Lookup(Socket);

impl Lookup {
    pub fn start(name: &str) -> Result<Self> {
        Ok(Self(Socket::open(Server::connect()?, RESOLVE, 0, name)?.0))
    }
    pub fn result(&self, timeout_ms: u64) -> Result<Vec<Ipv4Addr>> {
        let mut out = vec![0; 256];
        let (len, _) = self.0.receive(&mut out, timeout_ms)?;
        Ok(out[..len].as_chunks::<4>().0.iter().map(|&a| Ipv4Addr::from(a)).collect())
    }
    pub fn events_fd(&self) -> u64 {
        self.0.events
    }
}
/// The addresses of a name such as "example.com", or of "10.0.0.1"
pub fn resolve(name: &str, timeout_ms: u64) -> Result<Vec<Ipv4Addr>> {
    Lookup::start(name)?.result(timeout_ms)
}

/// How many milliseconds another computer takes to answer
pub fn ping(to: Ipv4Addr, timeout_ms: u64) -> Result<u64> {
    let (socket, _) = Socket::open(Server::connect()?, PING, address_to(SocketAddrV4::new(to, 0)), "")?;
    let mut out = [0; 8];
    socket.receive(&mut out, timeout_ms)?;
    Ok(u64::from_le_bytes(out))
}

pub fn status() -> Result<Status> {
    let mut out = [0; Status::SIZE];
    ask(&*Server::connect()?, STATUS, [0; 2], NO_HANDLE, &mut out, 0)?;
    Ok(Status::from_bytes(out))
}
