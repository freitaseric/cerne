//! Playing sound. `abi::audio` describes what happens underneath.
//!
//! A program with a window calls `try_write` from a timer, at least every half
//! second. It takes what fits into the queue, which holds a second or more.
//! Others use `write`, which waits, or `poll` with `wake_fd`.
use crate::*;
pub use abi::audio::*;

/// How long a driver may take to come back before its streams are given up
const PATIENCE_MS: u64 = 5000;
const CALL_MS: u64 = 2000;

fn ask(server: u64, op: u32, args: [u64; 3], handle: u64, data: &[u8]) -> Result<[u64; 3]> {
    let mut m = message(op, args, &mut [], 0);
    (m.data, m.len, m.handles[0]) = (data.as_ptr() as u64, data.len() as u64, handle);
    call(server, &mut m, CALL_MS)?;
    match m.op {
        0 => Ok(m.args),
        e => Err(Errno::from_raw(e as i64).unwrap_or(Errno::Invalid)),
    }
}

/// Ask the cards one after the other, and return the first that is not without
/// outputs, with its answer. `NotFound` if there is none.
fn find(op: u32, args: [u64; 3], handle: u64) -> Result<(u64, [u64; 3])> {
    for n in 0..8 {
        let Ok(server) = connect(&alloc::format!("dev:audio{n}")) else { continue };
        match ask(server, op, args, handle, &[]) {
            Ok(answer) => return Ok((server, answer)),
            Err(e) => {
                close(server)?;
                // One that fails in some other way is the right one.
                if e != Errno::NotFound && e != Errno::PeerGone {
                    return Err(e);
                }
            }
        }
    }
    Err(Errno::NotFound)
}

/// Something that plays. Sounds are added to those of other streams and programs.
/// Dropping it ends the sound at once; see `finish`.
///
/// If the driver restarts, this goes on by itself, without what was still queued.
/// Meanwhile, nothing is taken.
pub struct Stream {
    /// None while the driver is gone, since `lost_ms`
    link: Option<Link>,
    lost_ms: u64,
    rate: u32,
    channels: u16,
    volume: u64,
    paused: bool,
    position: u64,
    /// The position when all that was written has been heard
    end: u64,
}
struct Link {
    server: u64,
    id: u64,
    wake: u64,
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = (close(self.server), close(self.wake));
    }
}

impl Stream {
    /// `rate` in frames per second, such as 44100; `channels`: 1 or 2. `NotFound`
    /// if this computer cannot play sound.
    pub fn open(rate: u32, channels: u16) -> Result<Self> {
        let mut s = Self { link: None, lost_ms: 0, rate, channels, volume: MAX_VOLUME, paused: false, position: 0, end: 0 };
        s.connect()?;
        Ok(s)
    }
    fn connect(&mut self) -> Result<()> {
        let (wake, writer) = pipe()?;
        let opened = find(OPEN, [self.rate as u64, self.channels as u64, self.position], writer);
        close(writer)?;
        let (server, [id, ..]) = opened.inspect_err(|_| {
            let _ = close(wake);
        })?;
        self.link = Some(Link { server, id, wake });
        self.control()
    }
    /// Returns how many frames were taken, and 0 while the driver is gone.
    fn ask(&mut self, op: u32, args: [u64; 2], data: &[u8]) -> Result<u64> {
        if self.link.is_none() {
            match self.connect() {
                Ok(()) => {}
                Err(Errno::NotFound) if uptime_ms() - self.lost_ms < PATIENCE_MS => return Ok(0),
                Err(e) => return Err(e),
            }
        }
        let Some(link) = &self.link else { return Ok(0) };
        match ask(link.server, op, [link.id, args[0], args[1]], NO_HANDLE, data) {
            Ok([taken, position, _]) => {
                self.position = position;
                Ok(taken)
            }
            Err(Errno::PeerGone) => {
                (self.link, self.lost_ms) = (None, uptime_ms());
                // What was queued is lost.
                self.position = self.end;
                Ok(0)
            }
            Err(e) => Err(e),
        }
    }
    fn control(&mut self) -> Result<()> {
        self.ask(CONTROL, [self.volume, self.paused as u64], &[]).map(drop)
    }

    /// Queue as much as fits, without waiting. With two channels, `samples` are
    /// left, right, left and so on. Returns the number of samples taken.
    pub fn try_write(&mut self, samples: &[i16]) -> Result<usize> {
        let channels = self.channels as usize;
        let samples = &samples[..samples.len() / channels * channels];
        let mut done = 0;
        for part in samples.chunks(MAX_MESSAGE / 2) {
            let data = unsafe { core::slice::from_raw_parts(part.as_ptr() as *const u8, 2 * part.len()) };
            let frames = self.ask(WRITE, [0; 2], data)?;
            self.end += frames;
            let taken = frames as usize * channels;
            done += taken;
            if taken < part.len() {
                break;
            }
        }
        Ok(done)
    }
    /// Queue all of it, waiting for room. That may take forever during a pause.
    pub fn write(&mut self, mut samples: &[i16]) -> Result<()> {
        while samples.len() >= self.channels as usize {
            samples = &samples[self.try_write(samples)?..];
            if samples.len() >= self.channels as usize {
                self.wait(100);
            }
        }
        Ok(())
    }
    /// Wait until the driver has news, such as room in the queue, at most this long.
    fn wait(&self, ms: u64) {
        match &self.link {
            Some(link) => {
                if poll(&mut [PollItem { fd: link.wake, ready: 0 }], ms) == Ok(1) {
                    let _ = read(link.wake, &mut [0; 64]);
                }
            }
            None => sleep_ms(20),
        }
    }
    /// For `poll`: ready when there is room again after `try_write` has not taken
    /// everything, and when all has been used up. Read it empty before the next
    /// `try_write`. None while the driver is gone; call `try_write` again then,
    /// after a moment. Another one after each time it was gone.
    pub fn wake_fd(&self) -> Option<u64> {
        self.link.as_ref().map(|l| l.wake)
    }
    /// The number of frames that have been heard, or what `restart_at` made of it
    pub fn position(&mut self) -> Result<u64> {
        self.ask(WRITE, [0; 2], &[])?;
        Ok(self.position)
    }
    /// Has all that was written been heard?
    pub fn is_finished(&mut self) -> Result<bool> {
        Ok(self.position()? == self.end)
    }
    /// Wait for that, but not during a pause.
    pub fn finish(&mut self) -> Result<()> {
        while !self.paused && !self.is_finished()? {
            sleep_ms(10);
        }
        Ok(())
    }
    pub fn set_paused(&mut self, paused: bool) -> Result<()> {
        self.paused = paused;
        self.control()
    }
    /// 0 to `MAX_VOLUME`, of this stream only
    pub fn set_volume(&mut self, volume: u64) -> Result<()> {
        self.volume = volume;
        self.control()
    }
    /// Forget what is queued: the next `write` goes on from another place, whose
    /// position this is.
    pub fn restart_at(&mut self, position: u64) -> Result<()> {
        // First here, in case the driver is gone
        self.end = position.min(MAX_POSITION);
        self.position = self.end;
        self.ask(DISCARD, [self.end, 0], &[]).map(drop)
    }
}

/// The volume of everything, 0 to `MAX_VOLUME`, and whether it is muted
pub fn system_volume() -> Result<(u64, bool)> {
    change_system(KEEP, KEEP)
}
pub fn set_system_volume(volume: u64) -> Result<(u64, bool)> {
    change_system(volume.min(MAX_VOLUME), KEEP)
}
pub fn set_system_muted(muted: bool) -> Result<(u64, bool)> {
    change_system(KEEP, muted as u64)
}
fn change_system(volume: u64, muted: u64) -> Result<(u64, bool)> {
    let (server, [volume, muted, _]) = find(SYSTEM_VOLUME, [volume, muted, 0], NO_HANDLE)?;
    close(server)?;
    Ok((volume, muted != 0))
}
/// How often the driver was too late, and for how many frames
pub fn statistics() -> Result<(u64, u64)> {
    let (server, [times, frames, _]) = find(STATISTICS, [0; 3], NO_HANDLE)?;
    close(server)?;
    Ok((times, frames))
}
