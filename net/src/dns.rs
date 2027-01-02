//! Finding the address of a name, as in RFC 1035: questions to a recursive
//! server, and a cache. Names are kept as in packets: each label follows its
//! length, in small letters, and a 0 ends the name.
use crate::{wire::*, Random, Result, Time};
use abi::Errno;
use alloc::{collections::BTreeMap, vec, vec::Vec};
use core::net::Ipv4Addr;

pub const PORT: u16 = 53;
const MAX_NAME: usize = 255;
const MAX_CACHED: usize = 64;
const MAX_ADDRESSES: usize = 16;
/// How often a question is sent, in total. The servers take turns.
const TRIES: usize = 6;
const PATIENCE: Time = 2000;
const LONGEST_LIFE: u32 = 86400;
const A: u16 = 1;
const CNAME: u16 = 5;
const INTERNET: u16 = 1;

/// "www.example.com" in the form used in packets. None if it cannot be a name.
pub fn encode(name: &str) -> Option<Vec<u8>> {
    let name = name.strip_suffix('.').unwrap_or(name);
    let mut out = Vec::new();
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 || !label.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        out.push(label.len() as u8);
        out.extend(label.bytes().map(|b| b.to_ascii_lowercase()));
    }
    out.push(0);
    (out.len() <= MAX_NAME).then_some(out)
}

/// The name at `at`, and where it ends. The rest of a name can be elsewhere in
/// the packet, but only further ahead, so this always ends.
fn read_name(p: &[u8], mut at: usize) -> Option<(Vec<u8>, usize)> {
    let (mut name, mut end, mut limit) = (Vec::new(), None, at);
    loop {
        let len = *p.get(at)? as usize;
        match len >> 6 {
            0 => {
                name.extend(p.get(at..at + 1 + len)?.iter().map(u8::to_ascii_lowercase));
                at += 1 + len;
                if name.len() > MAX_NAME {
                    return None;
                }
                if len == 0 {
                    return Some((name, end.unwrap_or(at)));
                }
            }
            3 => {
                end = end.or(Some(at + 2));
                at = be16(p, at)? as usize & 0x3FFF;
                if at >= limit {
                    return None;
                }
                limit = at;
            }
            _ => return None,
        }
    }
}

enum Answer {
    Found(Vec<Ipv4Addr>, u32),
    NotFound,
    /// This server cannot tell.
    Failed,
}

/// None if this does not answer the question.
fn parse(p: &[u8], id: u16, name: &[u8]) -> Option<Answer> {
    let (flags, answers) = (be16(p, 2)?, be16(p, 6)?);
    let (asked, mut at) = read_name(p, 12)?;
    let fits = be16(p, 0)? == id && flags & 0xF800 == 0x8000 && be16(p, 4)? == 1;
    if !fits || asked != name || be16(p, at)? != A || be16(p, at + 2)? != INTERNET {
        return None;
    }
    at += 4;
    match flags & 15 {
        0 => {}
        3 => return Some(Answer::NotFound),
        _ => return Some(Answer::Failed),
    }
    // An alias comes before what it stands for. Other records, and what follows
    // if the answer was cut short, do not matter.
    let (mut name, mut found, mut life) = (asked, Vec::new(), LONGEST_LIFE);
    for _ in 0..answers {
        let Some((owner, next)) = read_name(p, at) else { break };
        let (Some(kind), Some(class), Some(ttl), Some(len)) = (be16(p, next), be16(p, next + 2), be32(p, next + 4), be16(p, next + 8))
        else {
            break;
        };
        let start = next + 10;
        let Some(data) = p.get(start..start + len as usize) else { break };
        at = start + data.len();
        if owner != name || class != INTERNET {
            continue;
        }
        match (kind, data.len()) {
            (A, 4) if found.len() < MAX_ADDRESSES => found.extend(address(data, 0)),
            (CNAME, _) => name = read_name(p, start)?.0,
            _ => continue,
        }
        life = life.min(ttl);
    }
    Some(match found.is_empty() {
        false => Answer::Found(found, life),
        true if flags & 0x0200 != 0 => Answer::Failed, // cut short before the first address
        true => Answer::NotFound,
    })
}

pub struct Query {
    name: Vec<u8>,
    id: u16,
    pub port: u16,
    server: Ipv4Addr,
    tries: usize,
    /// When to ask again
    next: Time,
    /// `Busy` while there is none
    pub result: Result<Vec<Ipv4Addr>>,
}

/// name -> its addresses, and until when they are valid
#[derive(Default)]
pub struct Cache(BTreeMap<Vec<u8>, (Vec<Ipv4Addr>, Time)>);

impl Cache {
    fn add(&mut self, now: Time, name: Vec<u8>, addresses: Vec<Ipv4Addr>, seconds: u32) {
        if seconds == 0 {
            return;
        }
        if self.0.len() >= MAX_CACHED {
            let first = self.0.iter().min_by_key(|(_, e)| e.1).map(|(name, _)| name.clone());
            first.map(|name| self.0.remove(&name));
        }
        self.0.insert(name, (addresses, now + seconds as Time * 1000));
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Query {
    /// Looks at addresses in text form and into the cache first.
    pub fn new(now: Time, text: &str, cache: &Cache) -> Result<Self> {
        let name = encode(text).ok_or(Errno::Invalid)?;
        let result = match (text.parse(), cache.0.get(&name)) {
            (Ok(address), _) => Ok(vec![address]),
            _ if name == b"\x09localhost\0" => Ok(vec![Ipv4Addr::LOCALHOST]),
            (_, Some((addresses, until))) if *until > now => Ok(addresses.clone()),
            _ => Err(Errno::Busy),
        };
        Ok(Self { name, id: 0, port: 0, server: Ipv4Addr::UNSPECIFIED, tries: 0, next: now, result })
    }
    pub fn next_event(&self) -> Option<Time> {
        (self.result == Err(Errno::Busy)).then_some(self.next)
    }
    /// The question that is due, and to whom
    pub fn poll(&mut self, now: Time, servers: &[Ipv4Addr], random: &mut Random) -> Option<(Ipv4Addr, Vec<u8>)> {
        if self.next_event().is_none_or(|t| t > now) {
            return None;
        }
        if servers.is_empty() || self.tries == TRIES {
            self.result = Err(if servers.is_empty() { Errno::Unreachable } else { Errno::TimedOut });
            return None;
        }
        // All of this is new each time, so a forged answer has to guess it.
        let r = random();
        (self.id, self.port) = (r as u16, (r >> 16) as u16 | 0xC000);
        self.server = servers[self.tries % servers.len()];
        (self.tries, self.next) = (self.tries + 1, now + PATIENCE);
        let mut p = vec![0; 12];
        put(&mut p, 0, &self.id.to_be_bytes());
        put(&mut p, 2, &[1, 0, 0, 1]); // recursion desired, one question
        p.extend(&self.name);
        p.extend([0, A as u8, 0, INTERNET as u8]);
        Some((self.server, p))
    }
    /// For a packet that arrived at our port
    pub fn input(&mut self, now: Time, from: Ipv4Addr, p: &[u8], cache: &mut Cache) {
        if from != self.server || self.result != Err(Errno::Busy) {
            return;
        }
        match parse(p, self.id, &self.name) {
            None => {}
            Some(Answer::Found(addresses, seconds)) => {
                cache.add(now, self.name.clone(), addresses.clone(), seconds);
                self.result = Ok(addresses);
            }
            Some(Answer::NotFound) => self.result = Err(Errno::NotFound),
            Some(Answer::Failed) => self.next = now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SERVERS: [Ipv4Addr; 2] = [Ipv4Addr::new(10, 0, 2, 3), Ipv4Addr::new(10, 0, 2, 4)];

    /// "www.example.com" is an alias for "example.com", with the usual pointers.
    const ANSWER: &[u8] = b"\x12\x34\x81\x80\0\x01\0\x02\0\0\0\0\
        \x03www\x07example\x03com\0\0\x01\0\x01\
        \xC0\x0C\0\x05\0\x01\0\0\x01\x2C\0\x02\xC0\x10\
        \xC0\x10\0\x01\0\x01\0\0\0\x3C\0\x04\x5D\xB8\xD8\x22";

    fn random() -> Random {
        Box::new(|| 0x1234)
    }
    fn query(cache: &Cache) -> Query {
        Query::new(0, "WWW.Example.com.", cache).unwrap()
    }

    #[test]
    fn asks_and_remembers() {
        let mut cache = Cache::default();
        let mut q = query(&cache);
        let (to, p) = q.poll(0, &SERVERS, &mut random()).unwrap();
        assert_eq!(to, SERVERS[0]);
        assert_eq!(p, b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x03www\x07example\x03com\0\0\x01\0\x01");
        q.input(5, SERVERS[1], ANSWER, &mut cache);
        assert_eq!(q.result, Err(Errno::Busy), "from the wrong server");
        q.input(5, SERVERS[0], ANSWER, &mut cache);
        let address = Ipv4Addr::new(93, 184, 216, 34);
        assert_eq!(q.result, Ok(vec![address]));
        // For as long as the shortest of the two records
        assert_eq!(Query::new(60_004, "www.example.com", &cache).unwrap().result, Ok(vec![address]));
        assert_eq!(Query::new(60_005, "www.example.com", &cache).unwrap().result, Err(Errno::Busy));
    }

    #[test]
    fn servers_take_turns() {
        let (mut cache, mut r) = (Cache::default(), random());
        let mut q = query(&cache);
        assert_eq!(q.poll(0, &SERVERS, &mut r).unwrap().0, SERVERS[0]);
        // The first one fails at once.
        let mut failed = ANSWER[..33].to_vec();
        put(&mut failed, 3, &[0x82, 0, 1, 0, 0]);
        q.input(1, SERVERS[0], &failed, &mut cache);
        assert_eq!(q.poll(1, &SERVERS, &mut r).unwrap().0, SERVERS[1]);
        assert!(q.poll(2000, &SERVERS, &mut r).is_none());
        let mut asked = 2;
        while let Some(t) = q.next_event() {
            asked += q.poll(t, &SERVERS, &mut r).is_some() as usize;
        }
        assert_eq!((asked, q.result), (TRIES, Err(Errno::TimedOut)));
        let mut q = query(&cache);
        q.poll(0, &SERVERS, &mut r);
        failed[3] = 0x83;
        q.input(1, SERVERS[0], &failed, &mut cache);
        assert_eq!(q.result, Err(Errno::NotFound));
    }

    #[test]
    fn an_answer_has_to_fit() {
        let name = encode("www.example.com").unwrap();
        let found = |p: &[u8]| matches!(parse(p, 0x1234, &name), Some(Answer::Found(..)));
        assert!(found(ANSWER));
        for at in [0, 1, 2, 5, 13, 30, 32] {
            let mut p = ANSWER.to_vec();
            p[at] ^= 0x80 | 2;
            assert!(!found(&p), "byte {at}");
        }
        for len in 0..ANSWER.len() {
            assert!(!found(&ANSWER[..len]), "{len} bytes");
        }
        // An address of another name
        let mut p = ANSWER.to_vec();
        p[46] = 0x14;
        assert!(!found(&p));
    }

    #[test]
    fn names() {
        assert!(encode("").is_none() && encode("a..b").is_none() && encode("a b").is_none() && encode("ação.br").is_none());
        assert!(encode(&"a".repeat(64)).is_none() && encode(&"a".repeat(63)).is_some());
        assert!(encode(&"a.".repeat(127)).is_some() && encode(&"a.".repeat(128)).is_none());
        // Pointers to themselves, in circles, ahead, and beyond the end
        for p in [&[0xC0, 0][..], &[1, b'a', 0xC0, 0], &[0xC0, 2, 0xC0, 0], &[0xC0, 2, 0], &[0xFF, 0xFF], &[0xC0], &[0x40, 0], &[5, 1]] {
            for at in 0..p.len() {
                if p[at] != 0 && p[at] != 1 && p[at] != 2 {
                    assert!(read_name(p, at).is_none(), "{p:?} at {at}");
                }
            }
        }
        // As long as possible, in pieces that point to each other
        let mut p = vec![0];
        for i in 0..1000u16 {
            let before = if i == 0 { 0 } else { 1 + (i - 1) * 4 };
            p.extend([1, b'x', 0xC0 | (before >> 8) as u8, before as u8]);
        }
        assert_eq!(read_name(&p, 1 + 126 * 4).unwrap(), (encode(&"x.".repeat(127)).unwrap(), 1 + 127 * 4));
        assert!(read_name(&p, 1 + 127 * 4).is_none());
        for text in ["1.2.3.4", "localhost"] {
            assert!(Query::new(0, text, &Cache::default()).unwrap().result.is_ok());
        }
    }
}
