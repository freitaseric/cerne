//! Message passing. A server owns an endpoint; clients call it and wait for the
//! answer. The kernel uses the same mechanism to talk to drivers that run as
//! ordinary processes.
//!
//! If the server dies, its end is dropped and every waiting caller gets
//! `PeerGone`. Callers can also set a time limit, so nobody has to trust a
//! server to answer.
use crate::arch::interrupts;
use crate::file::Handle;
use crate::sched;
use crate::sync::{SpinLock, WaitQueue};
use abi::{Errno, FOREVER, MAX_MESSAGE};
use alloc::{collections::BTreeMap, string::String, sync::{Arc, Weak}, vec::Vec};

const MAX_CALLS: usize = 32;

#[derive(Clone, Default)]
pub struct Msg {
    pub op: u32,
    pub attempt: u32,
    pub args: [u64; 3],
    pub data: Vec<u8>,
    /// Files and shared memory only. Letting endpoints travel could create
    /// cycles that are never freed.
    pub handles: Vec<Handle>,
    pub sender: sched::Pid,
}

enum Call {
    Waiting(Msg),
    Taken,
    Answered(Result<Msg, Errno>),
}

struct State {
    open: bool,
    next_token: u64,
    /// In order of arrival, since tokens only grow.
    calls: BTreeMap<u64, Call>,
    /// Bit n: line `irqs[n]` fired since the server last looked.
    fired: u64,
}

pub struct Endpoint {
    name: Option<String>,
    irqs: Vec<u8>,
    state: SpinLock<State>,
    pub server: WaitQueue,
    pub clients: WaitQueue,
}

static NAMES: SpinLock<BTreeMap<String, Weak<Endpoint>>> = SpinLock::new(BTreeMap::new());

/// The receiving side. Dropping it closes the endpoint.
pub struct ServerEnd(pub Arc<Endpoint>);

impl Drop for ServerEnd {
    fn drop(&mut self) {
        self.0.state.lock().open = false;
        self.0.server.wake_all();
        self.0.clients.wake_all();
        if let Some(name) = &self.0.name {
            NAMES.lock().remove(name);
        }
    }
}

/// An endpoint without a name, reachable only through the returned objects.
/// `irqs` are the interrupt lines its server may wait for.
pub fn endpoint(irqs: Vec<u8>) -> ServerEnd {
    new_endpoint(None, irqs)
}
fn new_endpoint(name: Option<String>, irqs: Vec<u8>) -> ServerEnd {
    let state = State { open: true, next_token: 1, calls: BTreeMap::new(), fired: 0 };
    ServerEnd(Arc::new(Endpoint { name, irqs, state: SpinLock::new(state), server: WaitQueue::new(), clients: WaitQueue::new() }))
}

pub fn listen(name: String) -> Result<ServerEnd, Errno> {
    if name.is_empty() || name.len() > abi::NAME_MAX {
        return Err(Errno::Invalid);
    }
    let mut names = NAMES.lock();
    if names.contains_key(&name) {
        return Err(Errno::Busy);
    }
    let end = new_endpoint(Some(name.clone()), Vec::new());
    names.insert(name, Arc::downgrade(&end.0));
    Ok(end)
}
pub fn connect(name: &str) -> Result<Arc<Endpoint>, Errno> {
    NAMES.lock().get(name).and_then(Weak::upgrade).ok_or(Errno::NotFound)
}

impl Endpoint {
    /// Send a request and wait for the answer. With `interruptible`, killing
    /// the calling process ends the wait; kernel code in the middle of an
    /// operation passes false and a time limit instead.
    pub fn call(&self, mut msg: Msg, timeout_ms: u64, interruptible: bool) -> Result<Msg, Errno> {
        if msg.data.len() > MAX_MESSAGE {
            return Err(Errno::TooBig);
        }
        msg.sender = sched::current_pid();
        let token = {
            let mut s = self.state.lock();
            if !s.open {
                return Err(Errno::PeerGone);
            }
            if s.calls.len() >= MAX_CALLS {
                return Err(Errno::Busy);
            }
            let token = s.next_token;
            s.next_token += 1;
            s.calls.insert(token, Call::Waiting(msg));
            token
        };
        self.server.wake_all();
        let answer = self.clients.wait_limited(timeout_ms, interruptible, || {
            let mut s = self.state.lock();
            if matches!(s.calls.get(&token), Some(Call::Answered(_))) {
                let Some(Call::Answered(a)) = s.calls.remove(&token) else { unreachable!() };
                return Some(a);
            }
            (!s.open).then_some(Err(Errno::PeerGone))
        });
        // After a timeout or a closed endpoint the entry is still there.
        let leftover = self.state.lock().calls.remove(&token);
        drop(leftover);
        answer?
    }

    pub fn is_open(&self) -> bool {
        self.state.lock().open
    }
    pub fn has_request(&self) -> bool {
        self.state.lock().calls.values().any(|c| matches!(c, Call::Waiting(_)))
    }
    /// Take the oldest request, if its data fits into `capacity` bytes.
    pub fn receive(&self, timeout_ms: u64, capacity: usize) -> Result<(u64, Msg), Errno> {
        self.server.wait_limited(timeout_ms, true, || {
            let mut s = self.state.lock();
            let (&token, call) = s.calls.iter_mut().find(|(_, c)| matches!(c, Call::Waiting(_)))?;
            if matches!(call, Call::Waiting(m) if m.data.len() > capacity) {
                return Some(Err(Errno::TooBig));
            }
            let Call::Waiting(msg) = core::mem::replace(call, Call::Taken) else { unreachable!() };
            Some(Ok((token, msg)))
        })?
    }

    /// Answer a received request. `NotFound` if the caller has given up.
    pub fn reply(&self, token: u64, answer: Result<Msg, Errno>) -> Result<(), Errno> {
        {
            let mut s = self.state.lock();
            match s.calls.get_mut(&token) {
                Some(c @ Call::Taken) => *c = Call::Answered(answer),
                _ => return Err(Errno::NotFound),
            }
        }
        self.clients.wake_all();
        Ok(())
    }

    /// Called by the interrupt handler. The line stays masked until the server
    /// waits again, so a stuck device cannot flood the CPU.
    pub fn interrupt(&self, irq: u8) {
        if let Some(n) = self.irqs.iter().position(|&i| i == irq) {
            interrupts::mask(irq);
            self.state.lock().fired |= 1 << n;
            self.server.wake_all();
        }
    }
    /// Wait until one of this server's interrupt lines has fired.
    pub fn wait_interrupt(&self, timeout_ms: u64) -> Result<u64, Errno> {
        if self.irqs.is_empty() {
            return Err(Errno::Denied);
        }
        self.irqs.iter().for_each(|&i| interrupts::unmask(i));
        self.server.wait_limited(timeout_ms, true, || {
            let fired = core::mem::take(&mut self.state.lock().fired);
            (fired != 0).then_some(fired)
        })
    }
}

const _: () = assert!(FOREVER == u64::MAX);
