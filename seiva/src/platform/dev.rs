//! Hot reload, on the developer's computer. One process keeps the window and
//! runs the application in a second one. When the program file changes, the
//! second one is replaced and gets back the state declared with `Ui::saved`.
//!
//! Messages from the application go over its standard output, which it may
//! also print to: MAGIC, a kind, a length, and that many bytes. To it, over its
//! standard input, go the state once and then events of 9 bytes.
use super::pc::density;
use super::Platform;
use abi::gui::Event;
use canvas::Canvas;
use std::io::{self, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

pub(crate) const CHILD: &str = "SEIVA_DEV_CHILD";
const MAGIC: &[u8; 4] = b"\0SV\x01";
const FRAME: u8 = b'F';
const STATE: u8 = b'S';

fn encode(event: Event) -> [u8; 9] {
    let mut b = [0; 9];
    let mut point = |kind, x: i16, y: i16| {
        b[0] = kind;
        b[1..3].copy_from_slice(&x.to_le_bytes());
        b[3..5].copy_from_slice(&y.to_le_bytes());
    };
    match event {
        Event::Down { x, y } => point(1, x, y),
        Event::Up { x, y } => point(2, x, y),
        Event::Drag { x, y } => point(3, x, y),
        Event::Wheel { by, x, y } => {
            point(4, x, y);
            b[5..7].copy_from_slice(&(by as i16).to_le_bytes());
        }
        Event::Key { code, ch, mods } => {
            b[0] = 5;
            b[1..3].copy_from_slice(&code.to_le_bytes());
            b[3..7].copy_from_slice(&ch.map_or(u32::MAX, u32::from).to_le_bytes());
            b[7..9].copy_from_slice(&mods.to_le_bytes());
        }
        Event::Close | Event::Focus(_) => {}
    }
    b
}
fn decode(b: [u8; 9]) -> Option<Event> {
    let short = |i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
    let (x, y) = (short(1), short(3));
    Some(match b[0] {
        1 => Event::Down { x, y },
        2 => Event::Up { x, y },
        3 => Event::Drag { x, y },
        4 => Event::Wheel { by: short(5) as _, x, y },
        5 => Event::Key {
            code: short(1) as u16,
            ch: char::from_u32(u32::from_le_bytes([b[3], b[4], b[5], b[6]])),
            mods: short(7) as u16,
        },
        _ => return None,
    })
}

// --- The application's side

pub(crate) struct Remote {
    size: (i32, i32),
    pixels: Vec<u32>,
    events: Receiver<Event>,
    state: Vec<u8>,
    sent: Vec<u8>,
    started: Instant,
}

fn send(kind: u8, data: &[u8]) {
    let mut out = io::stdout().lock();
    let written = out
        .write_all(MAGIC)
        .and_then(|_| out.write_all(&[kind]))
        .and_then(|_| out.write_all(&(data.len() as u32).to_le_bytes()))
        .and_then(|_| out.write_all(data))
        .and_then(|_| out.flush());
    // The window is gone.
    if written.is_err() {
        std::process::exit(0);
    }
}

impl Remote {
    pub fn new(w: i32, h: i32) -> Self {
        let mut input = io::stdin().lock();
        let mut length = [0; 4];
        let mut state = Vec::new();
        if input.read_exact(&mut length).is_ok() {
            let _ = input.take(u32::from_le_bytes(length) as u64).read_to_end(&mut state);
        }
        let (to, events) = channel();
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            let mut b = [0; 9];
            while input.read_exact(&mut b).is_ok() {
                if decode(b).is_some_and(|e| to.send(e).is_err()) {
                    break;
                }
            }
        });
        Self { size: (w, h), pixels: vec![0; (w * h * density() * density()) as usize], events, state, sent: Vec::new(), started: Instant::now() }
    }
}

impl Platform for Remote {
    fn size(&self) -> (i32, i32) {
        self.size
    }
    fn canvas(&mut self) -> Canvas<'_> {
        Canvas::scaled(&mut self.pixels, self.size.0, self.size.1, density())
    }
    fn present(&mut self) {
        let bytes: Vec<u8> = self.pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        send(FRAME, &bytes);
    }
    fn event(&mut self, wait_ms: Option<u64>) -> Option<Event> {
        match self.events.recv_timeout(Duration::from_millis(wait_ms.unwrap_or(1000))) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Event::Close),
        }
    }
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
    fn restored(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.state)
    }
    fn keeps_state(&self) -> bool {
        true
    }
    fn keep(&mut self, state: Vec<u8>) {
        if state != self.sent {
            send(STATE, &state);
            self.sent = state;
        }
    }
}

// --- The window's side

/// Read messages, and pass on whatever else the application prints.
fn receive(from: impl Read, mut got: impl FnMut(u8, Vec<u8>) -> bool, other: &mut impl Write) {
    let mut from = BufReader::new(from);
    let mut matched = 0;
    let mut byte = [0];
    while from.read_exact(&mut byte).is_ok() {
        if byte[0] == MAGIC[matched] {
            matched += 1;
        } else {
            let _ = other.write_all(&MAGIC[..matched]);
            matched = (byte[0] == MAGIC[0]) as usize;
            if matched == 0 {
                let _ = other.write_all(&byte);
                let _ = other.flush();
            }
        }
        if matched == MAGIC.len() {
            matched = 0;
            let mut head = [0; 5];
            if from.read_exact(&mut head).is_err() {
                break;
            }
            let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as u64;
            let mut data = Vec::new();
            if (&mut from).take(length).read_to_end(&mut data).ok() != Some(length as usize) || !got(head[0], data) {
                break;
            }
        }
    }
}

struct App {
    child: Child,
    messages: Receiver<(u8, Vec<u8>)>,
}
impl App {
    fn start(program: &std::path::Path, state: &[u8]) -> io::Result<App> {
        let mut child = Command::new(program)
            .args(std::env::args_os().skip(1))
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = child.stdin.as_mut().expect("piped");
        input.write_all(&(state.len() as u32).to_le_bytes())?;
        input.write_all(state)?;
        let output = child.stdout.take().expect("piped");
        let (to, messages) = channel();
        std::thread::spawn(move || receive(output, |kind, data| to.send((kind, data)).is_ok(), &mut io::stdout()));
        Ok(App { child, messages })
    }
    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn host(window: &mut impl Platform) {
    let program = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return eprintln!("hot reload: {e}"),
    };
    let modified = || std::fs::metadata(&program).and_then(|m| m.modified()).ok();
    let start = |state: &[u8]| App::start(&program, state).map_err(|e| eprintln!("hot reload: {e}")).ok();
    let (mut loaded, mut seen): (Option<SystemTime>, _) = (modified(), None);
    let mut state = Vec::new();
    let mut app = start(&state);
    let mut checked = Instant::now();
    loop {
        if let Some(a) = &mut app {
            let mut frame = None;
            for (kind, data) in a.messages.try_iter() {
                match kind {
                    FRAME => frame = Some(data),
                    STATE => state = data,
                    _ => {}
                }
            }
            if let Some(data) = frame {
                let mut canvas = window.canvas();
                let (w, h) = (canvas.clip.w, canvas.clip.h);
                // shortcut: a new window size in app! needs ./app.sh dev again.
                if data.len() == (w * h * canvas.scale() * canvas.scale()) as usize * 4 {
                    let pixels: Vec<u32> = data.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect();
                    // SAFETY: `pixels` holds as many as the canvas has.
                    unsafe { canvas.copy(canvas::rect(0, 0, w, h), pixels.as_ptr()) };
                    window.present();
                } else {
                    eprintln!("hot reload: the window has another size now; start again");
                }
            }
            match a.child.try_wait() {
                // It ended by itself, as with seiva::quit().
                Ok(Some(status)) if status.success() => return,
                Ok(Some(status)) => {
                    eprintln!("hot reload: the application stopped ({status}); waiting for a new build");
                    app = None;
                }
                _ => {}
            }
        }
        if let Some(event) = window.event(Some(16)) {
            if matches!(event, Event::Close) {
                app.map(App::stop);
                return;
            }
            if let Some(input) = app.as_mut().and_then(|a| a.child.stdin.as_mut()) {
                let _ = input.write_all(&encode(event));
            }
        }
        if checked.elapsed() >= Duration::from_millis(200) {
            checked = Instant::now();
            let now = modified();
            // Only once the file has stopped changing
            if now.is_some() && now != loaded && now == seen {
                loaded = now;
                app.take().map(App::stop);
                app = start(&state);
                eprintln!("hot reload: done");
            }
            seen = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_survive_the_pipe() {
        let key = Event::Key { code: 0xD3, ch: Some('ç'), mods: 3 };
        for e in [Event::Down { x: -1, y: 700 }, Event::Wheel { by: -1, x: 2, y: 3 }, key] {
            assert_eq!(format!("{:?}", decode(encode(e)).unwrap()), format!("{e:?}"));
        }
    }

    #[test]
    fn messages_are_told_apart_from_printing() {
        let mut stream = b"hello \0S ".to_vec();
        stream.extend(MAGIC);
        stream.extend([STATE, 2, 0, 0, 0, 7, 8]);
        stream.extend(b"bye");
        let (mut got, mut printed) = (Vec::new(), Vec::new());
        receive(&stream[..], |kind, data| { got.push((kind, data)); true }, &mut printed);
        assert_eq!(got, [(STATE, vec![7, 8])]);
        assert_eq!(printed, b"hello \0S bye");
    }
}
