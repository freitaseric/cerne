//! A terminal window with a shell in it.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{string::String, vec, vec::Vec};
use user::ui::{color, key, rect, Event, Window, CH, CTRL, CW};
use user::*;

entry!(main);

// At first, and at least
const COLUMNS: i32 = 80;
const ROWS: i32 = 28;
const MIN_COLUMNS: i32 = 20;
const MIN_ROWS: i32 = 4;
const HISTORY: usize = 1000;
const PAD: i32 = 4;

struct Terminal {
    columns: usize,
    rows: usize,
    /// History followed by the visible lines; the last one is being written.
    lines: Vec<Vec<char>>,
    column: usize,
    /// How far we have scrolled back
    back: usize,
    /// Bytes of a character that has not arrived completely
    partial: Vec<u8>,
}

impl Terminal {
    fn put(&mut self, c: char) {
        match c {
            '\n' => self.new_line(),
            '\r' => self.column = 0,
            '\x08' => self.column = self.column.saturating_sub(1),
            '\x0c' => {
                self.lines = vec![Vec::new()];
                self.column = 0;
            }
            '\t' => (0..8 - self.column % 8).for_each(|_| self.put(' ')),
            c if c < ' ' => {}
            c => {
                if self.column >= self.columns {
                    self.new_line();
                }
                let line = self.lines.last_mut().unwrap();
                while line.len() <= self.column {
                    line.push(' ');
                }
                line[self.column] = c;
                self.column += 1;
            }
        }
    }
    fn new_line(&mut self) {
        self.lines.push(Vec::new());
        self.column = 0;
        if self.lines.len() > HISTORY + self.rows {
            self.lines.drain(..HISTORY / 4);
        }
    }
    fn write(&mut self, bytes: &[u8]) {
        self.partial.extend_from_slice(bytes);
        let data = core::mem::take(&mut self.partial);
        let mut rest = &data[..];
        while !rest.is_empty() {
            let (good, bad) = match core::str::from_utf8(rest) {
                Ok(_) => (rest.len(), 0),
                Err(e) => match e.error_len() {
                    Some(n) => (e.valid_up_to(), n),
                    None => {
                        // Cut off in the middle: keep it for next time.
                        self.partial = rest[e.valid_up_to()..].to_vec();
                        (e.valid_up_to(), rest.len() - e.valid_up_to())
                    }
                },
            };
            core::str::from_utf8(&rest[..good]).unwrap().chars().for_each(|c| self.put(c));
            if bad > 0 && self.partial.is_empty() {
                self.put('?');
            }
            rest = &rest[good + bad..];
        }
    }
    fn draw(&self, w: &mut Window) {
        let size = rect(0, 0, w.w, w.h);
        let mut c = w.canvas();
        c.fill(size, color::NIGHT);
        let first = self.lines.len().saturating_sub(self.rows + self.back);
        for (row, line) in self.lines[first..].iter().take(self.rows).enumerate() {
            let y = PAD + row as i32 * CH;
            for (i, &ch) in line.iter().enumerate() {
                c.glyph(PAD + i as i32 * CW, y, ch, color::GLOW);
            }
        }
        if self.back == 0 {
            let row = (self.lines.len() - 1 - first) as i32;
            let column = self.column.min(self.columns - 1) as i32;
            c.fill(rect(PAD + column * CW, PAD + row * CH + CH - 2, CW, 2), 0x7FD1B9);
        }
        w.present();
    }
    fn scroll(&mut self, by: isize) {
        let most = self.lines.len().saturating_sub(self.rows);
        self.back = self.back.saturating_add_signed(by).min(most);
    }
    /// As many characters as fit. Lines that are longer are cut off.
    fn fit(&mut self, w: &Window) {
        self.columns = ((w.w - 2 * PAD) / CW) as usize;
        self.rows = ((w.h - 2 * PAD) / CH) as usize;
        self.scroll(0);
    }
}

/// Start a shell connected to pipes: (its pid, its input, its output)
fn start_shell() -> Result<(u64, u64, u64)> {
    let ((shell_in, input), (output, shell_out)) = (pipe()?, pipe()?);
    // Children get our descriptors 0 to 2, so lend them out for a moment.
    const SAVED: u64 = 40;
    for fd in 0..3 {
        duplicate(fd, SAVED + fd)?;
        duplicate(if fd == 0 { shell_in } else { shell_out }, fd)?;
    }
    let pid = spawn("/bin/sh", "");
    for fd in 0..3 {
        duplicate(SAVED + fd, fd)?;
        close(SAVED + fd)?;
    }
    close(shell_in)?;
    close(shell_out)?;
    Ok((pid?, input, output))
}

fn main(_: &str) -> i64 {
    let size = |columns: i32, rows: i32| (columns * CW + 2 * PAD, rows * CH + 2 * PAD);
    let ((width, height), (min_w, min_h)) = (size(COLUMNS, ROWS), size(MIN_COLUMNS, MIN_ROWS));
    let options = gui::RESIZABLE | gui::min_size(min_w as u16, min_h as u16);
    let mut w = Window::open_with("Terminal", width, height, options).unwrap();
    w.set_pointer(gui::shape::TEXT);
    let (shell, input, output) = start_shell().unwrap();
    let mut t = Terminal { columns: 0, rows: 0, lines: vec![Vec::new()], column: 0, back: 0, partial: Vec::new() };
    t.fit(&w);
    let mut buf = vec![0; 4096];
    loop {
        t.draw(&mut w);
        let mut items = [PollItem { fd: w.events_fd(), ready: 0 }, PollItem { fd: output, ready: 0 }];
        poll(&mut items, FOREVER).unwrap();
        if items[1].ready != 0 {
            match read(output, &mut buf) {
                Ok(0) | Err(_) => return 0, // the shell has ended
                Ok(n) => t.write(&buf[..n]),
            }
        }
        while let Some(e) = w.event(0) {
            match e {
                Event::Close => {
                    let _ = kill(shell);
                    return 0;
                }
                Event::Resize { w: width, h: height } => {
                    w.resize(width, height);
                    t.fit(&w);
                }
                Event::Wheel { by: n, .. } => t.scroll(-3 * n as isize),
                Event::Key { code: key::PAGE_UP, .. } => t.scroll(t.rows as isize / 2),
                Event::Key { code: key::PAGE_DOWN, .. } => t.scroll(-(t.rows as isize / 2)),
                Event::Key { code: key::BACKSPACE, .. } => drop(try_write(input, &[8])),
                Event::Key { ch: Some(c), mods, .. } if mods & CTRL == 0 => {
                    t.back = 0;
                    // Typing far ahead of a program that does not read is lost.
                    let _ = try_write(input, String::from(c).as_bytes());
                }
                _ => {}
            }
        }
    }
}
