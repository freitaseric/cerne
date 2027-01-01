//! The screen. Until a program takes it over, kernel messages appear on it.
//! Only linear framebuffers with 32-bit pixels are supported.
use crate::mm::{phys_to_ptr, MAX_PHYS, PAGE};
use crate::sync::SpinLock;
use abi::{DisplayInfo, Errno};

const LOG: usize = 8192;
const TEXT: u32 = 0xC8D0D8;
const ALERT: u32 = 0xFF6060;

#[derive(Clone, Copy)]
pub struct Framebuffer {
    pub phys: u64,
    pub info: DisplayInfo,
}

struct Screen {
    fb: Option<Framebuffer>,
    /// A program is drawing; the kernel keeps its hands off.
    claimed: bool,
    column: usize,
    row: usize,
    /// The latest kernel messages, as a ring.
    log: [u8; LOG],
    logged: usize,
}

static SCREEN: SpinLock<Screen> =
    SpinLock::new(Screen { fb: None, claimed: false, column: 0, row: 0, log: [0; LOG], logged: 0 });

impl Framebuffer {
    pub fn pages(&self) -> usize {
        (self.info.stride as u64 * self.info.height as u64 * 4).div_ceil(PAGE) as usize
    }
    fn row(&self, y: usize) -> *mut u32 {
        unsafe { phys_to_ptr::<u32>(self.phys).add(y * self.info.stride as usize) }
    }
    fn clear_rows(&self, from: usize, to: usize) {
        for y in from..to.min(self.info.height as usize) {
            for x in 0..self.info.width as usize {
                unsafe { self.row(y).add(x).write_volatile(0) };
            }
        }
    }
}

impl Screen {
    fn draw(&mut self, bytes: &[u8], color: u32) {
        let Some(fb) = self.fb else { return };
        let (columns, rows) = (fb.info.width as usize / font::WIDTH, fb.info.height as usize / font::HEIGHT);
        for &b in bytes {
            if b == b'\n' || self.column >= columns {
                // At the bottom, continue at the top: scrolling would mean
                // reading video memory, which is very slow.
                self.column = 0;
                self.row = (self.row + 1) % rows;
                let y = self.row * font::HEIGHT;
                fb.clear_rows(y, y + 2 * font::HEIGHT);
            }
            if b == b'\n' {
                continue;
            }
            for (dy, line) in font::glyph(b as char).iter().enumerate() {
                let out = unsafe { fb.row(self.row * font::HEIGHT + dy).add(self.column * font::WIDTH) };
                for dx in 0..font::WIDTH {
                    let on = line >> (7 - dx) & 1 != 0;
                    unsafe { out.add(dx).write_volatile(if on { color } else { 0 }) };
                }
            }
            self.column += 1;
        }
    }
    fn restart(&mut self) {
        let Some(fb) = self.fb else { return };
        fb.clear_rows(0, fb.info.height as usize);
        (self.column, self.row) = (0, 0);
        let (log, logged) = (self.log, self.logged);
        for i in logged.saturating_sub(LOG)..logged {
            self.draw(&[log[i % LOG]], TEXT);
        }
    }
}

/// Add text to the log, and to the screen if it is ours.
pub fn log_text(text: &[u8]) {
    let mut s = SCREEN.lock();
    for &b in text {
        let at = s.logged % LOG;
        s.log[at] = b;
        s.logged += 1;
    }
    if !s.claimed {
        s.draw(text, TEXT);
    }
}
/// For panics: takes the screen back, whoever holds it or its lock.
pub fn panic_text(text: &[u8]) {
    unsafe { SCREEN.force() }.draw(text, ALERT);
}

pub fn available() -> bool {
    SCREEN.lock().fb.is_some()
}
pub fn attach(fb: Framebuffer) -> Result<(), Errno> {
    let i = fb.info;
    let end = fb.phys.checked_add(fb.pages() as u64 * PAGE).ok_or(Errno::Invalid)?;
    if end > MAX_PHYS || fb.phys % PAGE != 0 || i.stride < i.width || i.width < 320 || i.height < 200 {
        return Err(Errno::Invalid);
    }
    let mut s = SCREEN.lock();
    if s.fb.is_some() {
        return Err(Errno::Busy);
    }
    s.fb = Some(fb);
    s.restart();
    Ok(())
}
/// Hand the screen to a program, one at a time.
pub fn claim() -> Result<Framebuffer, Errno> {
    let mut s = SCREEN.lock();
    let fb = s.fb.ok_or(Errno::NotFound)?;
    if core::mem::replace(&mut s.claimed, true) {
        return Err(Errno::Busy);
    }
    Ok(fb)
}
pub fn release() {
    let mut s = SCREEN.lock();
    s.claimed = false;
    s.restart();
}
