//! The connection to the driver of the network card; see `abi::net`.
use alloc::{vec, vec::Vec};
use netstack::Stack;
use user::*;

const NAME: &str = "dev:net0";
/// How often to look for a driver. It can take a moment to come back, and a
/// computer without a card should not have to do much.
const LOOK: u64 = 50;
const LOOK_SLOWLY: u64 = 2000;
/// A driver that takes longer than this for an answer is stuck. Asking it again
/// all the time would keep us from the programs.
const PATIENCE: u64 = 1000;
const STUCK: u64 = 10_000;
/// Answers of the driver to look at before the programs have their turn
const ROUNDS: usize = 8;

struct Driver {
    fd: u64,
    /// Gets a byte when there is news
    events: u64,
}

pub struct Card {
    driver: Option<Driver>,
    /// When to look for one, and until when to do so often
    next_look: u64,
    hurry_until: u64,
    mac: [u8; 6],
    speed: u32,
    /// A frame that the driver had no room for
    unsent: Option<Vec<u8>>,
    /// The driver will tell when it has room again.
    full: bool,
    /// There may be more frames to fetch.
    more: bool,
    buf: Vec<u8>,
}

impl Card {
    pub fn new() -> Self {
        let buf = vec![0; MAX_MESSAGE];
        Self {
            driver: None,
            next_look: 0,
            hurry_until: 5000,
            mac: [0; 6],
            speed: 0,
            unsent: None,
            full: false,
            more: false,
            buf,
        }
    }
    /// The address, and the speed of the link
    pub fn state(&self) -> ([u8; 6], u32) {
        (self.mac, self.speed)
    }
    /// For `poll`
    pub fn events(&self) -> Option<u64> {
        self.driver.as_ref().map(|d| d.events)
    }
    pub fn next_event(&self) -> Option<u64> {
        match self.driver {
            None => Some(self.next_look),
            Some(_) => self.more.then_some(0),
        }
    }

    /// Carry frames in both directions.
    pub fn exchange(&mut self, stack: &mut Stack) {
        let now = uptime_ms();
        if self.driver.is_none() && now >= self.next_look {
            self.next_look = now + if now < self.hurry_until { LOOK } else { LOOK_SLOWLY };
            self.find(stack);
        }
        if let Err(e) = self.receive(stack).and_then(|()| self.send(stack)) {
            self.lose(e, stack);
            let _ = self.send(stack); // what goes to this computer itself
        }
    }
    fn find(&mut self, stack: &mut Stack) {
        let Ok(fd) = connect(NAME) else { return };
        let Ok((events, writer)) = pipe() else {
            let _ = close(fd);
            return;
        };
        self.driver = Some(Driver { fd, events });
        let result = self.call(net::OPEN, writer, 0);
        let _ = close(writer);
        match result {
            Ok(_) => stack.set_link(uptime_ms(), self.mac, self.speed != 0),
            Err(e) => self.lose(e, stack),
        }
    }
    /// The driver has ended, and the kernel starts another one; or it is stuck.
    fn lose(&mut self, why: Errno, stack: &mut Stack) {
        let Some(d) = self.driver.take() else { return };
        let _ = close(d.fd);
        let _ = close(d.events);
        let now = uptime_ms();
        (self.speed, self.unsent, self.full, self.more) = (0, None, false, false);
        (self.next_look, self.hurry_until) = (now + if why == Errno::TimedOut { STUCK } else { LOOK }, now + STUCK);
        stack.set_link(now, self.mac, false);
    }

    /// Returns the length of the answer, which is in `buf`.
    fn call(&mut self, op: u32, pipe: u64, len: usize) -> Result<usize> {
        let d = self.driver.as_ref().ok_or(Errno::NotFound)?;
        let mut m = message(op, [0; 3], &mut self.buf, len);
        m.handles[0] = pipe;
        call(d.fd, &mut m, PATIENCE)?;
        if m.op != 0 {
            return Err(Errno::from_raw(m.op as i64).unwrap_or(Errno::Io));
        }
        (self.mac, self.speed) = (net::mac_from(m.args[0]), m.args[1] as u32);
        Ok(m.len as usize)
    }
    fn receive(&mut self, stack: &mut Stack) -> Result<()> {
        let Some(d) = &self.driver else { return Ok(()) };
        let mut item = [PollItem { fd: d.events, ready: 0 }];
        if poll(&mut item, 0)? != 0 {
            if read(d.events, &mut [0; 64])? == 0 {
                return Err(Errno::PeerGone);
            }
            (self.full, self.more) = (false, true);
        }
        for _ in 0..ROUNDS {
            if !self.more {
                break;
            }
            let (len, now) = (self.call(net::RECEIVE, NO_HANDLE, 0)?, uptime_ms());
            stack.set_link(now, self.mac, self.speed != 0);
            self.more = len > 0;
            net::frames(&self.buf[..len]).for_each(|f| stack.receive_frame(now, f));
            // Answer while more arrives.
            self.send(stack)?;
        }
        Ok(())
    }
    fn send(&mut self, stack: &mut Stack) -> Result<()> {
        loop {
            stack.poll(uptime_ms());
            let mut sent = false;
            while !self.full {
                let Some(frame) = self.unsent.take().or_else(|| stack.transmit()) else { break };
                if self.driver.is_none() {
                    continue;
                }
                self.buf[..frame.len()].copy_from_slice(&frame);
                match self.call(net::SEND, NO_HANDLE, frame.len()) {
                    Ok(_) => sent = true,
                    Err(Errno::Full) => (self.unsent, self.full) = (Some(frame), true),
                    Err(e) => return Err(e),
                }
            }
            if !sent {
                return Ok(());
            }
        }
    }
}
