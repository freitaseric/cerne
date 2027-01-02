//! Driver for sound cards of the kind "High Definition Audio", and the server
//! that mixes what programs play. `abi::audio` is what they say to it.
//!
//! - `hda.rs`: the controller, and the buffer that the card plays from
//! - `codec.rs`: the way from there to the loudspeaker
//! - `mix.rs`, `resample.rs`: the streams of the programs
//!
//! The card runs only while there is something to hear, so that an idle computer
//! is left in peace.
#![no_std]
#![no_main]

extern crate alloc;

mod hda;
mod test;

use alloc::vec::Vec;
use ::audio::mix::{Mixer, Stream};
use hda::Card;
use user::audio::{CONTROL, DISCARD, KEEP, MAX_VOLUME, OPEN, STATISTICS, SYSTEM_VOLUME, WRITE};
use user::driver::{answer, Device};
use user::*;

entry!(main);

const MAX_STREAMS: usize = 32;
const MAX_STREAMS_EACH: usize = 8;
/// Keep the card running for this long after the last sound: some have parts that
/// take a while to play the rest, and more may come.
const LINGER_MS: u64 = 500;
/// Interrupts come every 21 ms. Should they not, this is early enough.
const PATIENCE_MS: u64 = 30;
/// The system's volume, for the next instance of this driver
const VOLUME_FILE: &str = "/tmp/audio";

fn main(args: &str) -> i64 {
    if args.starts_with("pci=") {
        drive(args)
    } else {
        test::main(args)
    }
}

struct Server {
    /// None if there is nothing that could be heard.
    card: Option<Card>,
    mixer: Mixer,
    next_id: u64,
    /// When something was last played, in the card's time
    last_sound: u64,
}

fn drive(args: &str) -> ! {
    let saved = read_text(VOLUME_FILE).unwrap_or_default();
    let (volume, muted) = saved.split_once(' ').unwrap_or(("", ""));
    let mut server = Server {
        card: Card::new(&Device::new(args)),
        mixer: Mixer::new(volume.parse().unwrap_or(MAX_VOLUME), muted == "1"),
        next_id: 1,
        last_sound: 0,
    };
    let mut buf = alloc::vec![0; MAX_MESSAGE];
    let mut m = message(0, [0; 3], &mut buf, 0);
    m.accept = 1;
    loop {
        server.play();
        // As in `driver::next`, but programs that end matter, too.
        if wait_interrupt(DRIVER_FD, 0).is_ok() {
            server.card.as_mut().map(Card::interrupt);
            continue;
        }
        match receive(DRIVER_FD, &mut m, 0) {
            Ok(token) => {
                let result = server.request(&mut m, &buf);
                if m.handles[0] != NO_HANDLE {
                    let _ = close(m.handles[0]);
                }
                let _ = answer(token, result, &[]);
                continue;
            }
            Err(Errno::TimedOut) => {}
            Err(_) => continue,
        }
        let pipes = server.mixer.streams.iter().filter_map(|s| s.pipe);
        let mut items: Vec<_> = [DRIVER_FD].into_iter().chain(pipes).map(|fd| PollItem { fd, ready: 0 }).collect();
        let running = server.card.as_ref().is_some_and(|c| c.running);
        let _ = poll(&mut items, if running { PATIENCE_MS } else { FOREVER });
        for gone in items[1..].iter().filter(|i| i.ready != 0) {
            server.hang_up(gone.fd);
        }
    }
}

impl Server {
    /// Keep the card supplied, or stop it.
    fn play(&mut self) {
        let Some(card) = &mut self.card else { return };
        let (mixer, last_sound) = (&mut self.mixer, &mut self.last_sound);
        let active = mixer.is_active();
        if !card.running && !active {
            mixer.streams.retain(|s| s.pipe.is_some());
            return;
        }
        let linger = LINGER_MS * card.format().rate / 1000;
        let mix = |time, out: &mut [_]| {
            if mixer.is_active() {
                *last_sound = time + out.len() as u64;
            }
            mixer.mix(time, out);
        };
        if card.running {
            card.advance(mix);
        } else {
            card.start(mix);
        }
        if !active && card.played > self.last_sound + linger {
            card.stop();
        }
        for i in 0..self.mixer.streams.len() {
            let s = &mut self.mixer.streams[i];
            let Some(pipe) = s.pipe.filter(|_| core::mem::take(&mut s.news)) else { continue };
            // A full one is fine: the program has something to read.
            if try_write(pipe, &[1]) == Err(Errno::PeerGone) {
                self.hang_up(pipe);
            }
        }
    }
    /// The program has closed its stream, or it has ended.
    fn hang_up(&mut self, pipe: u64) {
        if let Some(s) = self.mixer.streams.iter_mut().find(|s| s.pipe == Some(pipe)) {
            s.pipe = None;
            let _ = close(pipe);
        }
    }

    /// Takes the handle out of `m` if it keeps it.
    fn request(&mut self, m: &mut Message, data: &[u8]) -> Result<[u64; 3]> {
        let card = self.card.as_ref().ok_or(Errno::NotFound)?;
        let (now, mixer) = (card.played, &mut self.mixer);
        match m.op {
            OPEN => {
                // This write finds out whether it is a pipe.
                if m.handles[0] == NO_HANDLE || !matches!(try_write(m.handles[0], &[1]), Ok(()) | Err(Errno::Full)) {
                    return Err(Errno::Invalid);
                }
                let own = mixer.streams.iter().filter(|s| s.owner == m.sender).count();
                if own >= MAX_STREAMS_EACH || mixer.streams.len() >= MAX_STREAMS {
                    return Err(Errno::Quota);
                }
                let id = self.next_id;
                let stream = Stream::new(id, m.sender, m.handles[0], m.args, card.format().rate).ok_or(Errno::Invalid)?;
                mixer.streams.push(stream);
                m.handles[0] = NO_HANDLE;
                self.next_id += 1;
                Ok([id, 0, 0])
            }
            WRITE | CONTROL | DISCARD => {
                let own = |s: &&mut Stream| s.id == m.args[0] && s.owner == m.sender && s.pipe.is_some();
                let stream = mixer.streams.iter_mut().find(own).ok_or(Errno::Invalid)?;
                let mut taken = 0;
                match m.op {
                    WRITE => taken = stream.write(&data[..m.len as usize]).ok_or(Errno::Invalid)?,
                    CONTROL => stream.control(m.args[1], m.args[2] != 0),
                    _ => stream.discard(m.args[1]),
                }
                Ok([taken as u64, stream.position(now), stream.queued() as u64])
            }
            SYSTEM_VOLUME => {
                let [volume, muted, _] = m.args;
                if volume != KEEP {
                    mixer.volume = volume.min(MAX_VOLUME);
                }
                if muted != KEEP {
                    mixer.muted = muted != 0;
                }
                let state = [mixer.volume, mixer.muted as u64, 0];
                if [volume, muted] != [KEEP; 2] {
                    let _ = write_file(VOLUME_FILE, alloc::format!("{} {}", state[0], state[1]).as_bytes());
                }
                Ok(state)
            }
            STATISTICS => Ok([card.late.0, card.late.1, 0]),
            _ => Err(Errno::Invalid),
        }
    }
}
