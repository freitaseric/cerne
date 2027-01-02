//! The streams of the programs, and adding them up.
use crate::{resample::Resampler, Frame};
use abi::audio::{MAX_POSITION, MAX_VOLUME, QUEUE};
use alloc::{collections::VecDeque, vec::Vec};

/// Everything that starts, ends or changes does so within this many frames,
/// about 10 ms, because a jump would be heard as a click.
pub const FADE: usize = 512;
/// A volume that changes nothing
const FULL: i32 = 1 << 16;

/// The ear hears ratios. The third power comes close to that, and ends at 0.
fn gain(volume: u64) -> i32 {
    (FULL as u64 * volume.pow(3) / MAX_VOLUME.pow(3)) as i32
}
fn toward(gain: i32, target: i32) -> i32 {
    let step = FULL / FADE as i32;
    gain + (target - gain).clamp(-step, step)
}

pub struct Stream {
    pub id: u64,
    /// The process that may use it
    pub owner: u64,
    /// Writing end of the program's pipe. Without it, the stream fades out.
    pub pipe: Option<u64>,
    /// The program should get a byte in its pipe.
    pub news: bool,
    /// The last `WRITE` did not fit, and the program does not know of new room.
    refused: bool,
    channels: usize,
    /// First those that `resampler` still needs to see, then those to play
    queue: VecDeque<Frame>,
    resampler: Resampler,
    volume: i32,
    paused: bool,
    gain: i32,
    /// How many frames after a `discard` have been written, up to `FADE`
    risen: usize,
    /// The position of the next frame to play. It is below `floor` while the
    /// rest from before a `discard` fades out.
    next: i64,
    floor: i64,
    /// The mixer's time when this was last part of the sound, and for how many
    /// frames without a break
    until: u64,
    run: u64,
}

impl Stream {
    /// None if the format is not supported.
    pub fn new(id: u64, owner: u64, pipe: u64, [rate, channels, position]: [u64; 3], out_rate: u64) -> Option<Self> {
        if !(1..=2).contains(&channels) || position > MAX_POSITION {
            return None;
        }
        let resampler = Resampler::new(rate, out_rate)?;
        Some(Self {
            id,
            owner,
            pipe: Some(pipe),
            news: false,
            refused: false,
            channels: channels as usize,
            queue: VecDeque::from(alloc::vec![[0; 2]; resampler.history()]),
            resampler,
            volume: FULL,
            paused: false,
            gain: 0,
            risen: FADE,
            next: position as i64,
            floor: position as i64,
            until: 0,
            run: 0,
        })
    }
    /// Frames that wait to be played
    pub fn queued(&self) -> usize {
        self.queue.len() - self.resampler.history()
    }
    pub fn room(&self) -> usize {
        QUEUE.saturating_sub(self.queued())
    }
    /// Is there anything to hear from it?
    pub fn is_active(&self) -> bool {
        self.queued() > 0 && (self.gain > 0 || !self.paused && self.pipe.is_some())
    }
    /// Take as many frames as fit. None if these are not whole frames.
    pub fn write(&mut self, data: &[u8]) -> Option<usize> {
        let size = 2 * self.channels;
        if data.len() % size != 0 {
            return None;
        }
        let taken = (data.len() / size).min(self.room());
        for frame in data.chunks_exact(size).take(taken) {
            let sample = |i: usize| i16::from_le_bytes([frame[i], frame[i + 1]]);
            let mut frame = [sample(0), sample(size - 2)];
            if self.risen < FADE {
                frame = frame.map(|s| (s as i32 * self.risen as i32 / FADE as i32) as i16);
                self.risen += 1;
            }
            self.queue.push_back(frame);
        }
        if !data.is_empty() {
            self.refused = taken < data.len() / size;
        }
        Some(taken)
    }
    pub fn control(&mut self, volume: u64, paused: bool) {
        self.volume = gain(volume.min(MAX_VOLUME));
        self.paused = paused;
    }
    /// Forget what is queued, except for a short rest that fades out. What comes
    /// next has this position.
    pub fn discard(&mut self, position: u64) {
        let rest = if self.gain > 0 { self.queued().min(FADE) } else { 0 };
        self.queue.truncate(self.resampler.history() + rest);
        for (i, frame) in self.queue.iter_mut().rev().take(rest).enumerate() {
            *frame = frame.map(|s| (s as i32 * i as i32 / FADE as i32) as i16);
        }
        self.risen = 0;
        self.floor = position.min(MAX_POSITION) as i64;
        self.next = self.floor - rest as i64;
    }
    /// The position of what can be heard, where `now` is the mixer's time of it
    pub fn position(&self, now: u64) -> u64 {
        let ahead = self.resampler.input(self.until.saturating_sub(now).min(self.run)) as i64;
        (self.next - ahead).max(self.floor) as u64
    }
    /// Add the next frames to `out`. Returns how many there were.
    fn add(&mut self, out: &mut [[i32; 2]]) -> usize {
        let silent = self.paused || self.pipe.is_none();
        if !self.is_active() {
            self.gain = 0;
            return 0;
        }
        let queued = self.queued();
        let needed = self.resampler.window(out.len());
        let mut window: Vec<Frame> = self.queue.iter().copied().take(needed).collect();
        window.resize(needed, [0; 2]);
        let (mut at, mut count) = (0, 0);
        for o in out {
            if at >= queued || silent && self.gain == 0 {
                break;
            }
            // Nobody knows whether more will come in time, so end softly.
            let limit = (queued - at).min(FADE) as i32 * (FULL / FADE as i32);
            self.gain = toward(self.gain, if silent { 0 } else { self.volume }).min(limit);
            let (frame, on) = self.resampler.next(&window[at..]);
            for side in 0..2 {
                o[side] += (frame[side] as i64 * self.gain as i64 >> 16) as i32;
            }
            at += on;
            count += 1;
        }
        let at = at.min(queued);
        self.queue.drain(..at);
        self.next += at as i64;
        count
    }
}

pub struct Mixer {
    pub streams: Vec<Stream>,
    pub volume: u64,
    pub muted: bool,
    gain: i32,
}

impl Mixer {
    pub fn new(volume: u64, muted: bool) -> Self {
        let volume = volume.min(MAX_VOLUME);
        Self { streams: Vec::new(), volume, muted, gain: if muted { 0 } else { gain(volume) } }
    }
    pub fn is_active(&self) -> bool {
        self.streams.iter().any(Stream::is_active)
    }
    /// Fill `out`, which will be heard from `time` on.
    pub fn mix(&mut self, time: u64, out: &mut [Frame]) {
        let mut sum = alloc::vec![[0i32; 2]; out.len()];
        let mut silent = true;
        for s in &mut self.streams {
            let count = s.add(&mut sum);
            if count > 0 {
                if s.until != time {
                    s.run = 0;
                }
                s.run += count as u64;
                s.until = time + count as u64;
                s.news |= s.queued() == 0;
                silent = false;
            }
            if s.refused && s.room() >= QUEUE / 4 {
                (s.refused, s.news) = (false, true);
            }
        }
        self.streams.retain(|s| s.pipe.is_some() || s.is_active());
        let target = if self.muted { 0 } else { gain(self.volume) };
        if silent {
            self.gain = target;
        }
        for (o, s) in out.iter_mut().zip(sum) {
            self.gain = toward(self.gain, target);
            *o = s.map(|s| (s as i64 * self.gain as i64 >> 16).clamp(i16::MIN as i64, i16::MAX as i64) as i16);
        }
    }
}
