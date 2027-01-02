//! Windows on the desktop.
use crate::*;
use alloc::{string::String, vec};
use core::cell::Cell;
pub use abi::gui::{Event, ALT, CTRL, SHIFT};
pub use canvas::*;

pub struct Window {
    server: u64,
    id: u64,
    events: u64,
    pixels: &'static mut [u32],
    /// Memory with `pixels` that the desktop does not have yet, or `NO_HANDLE`
    unsent: Cell<u64>,
    pub w: i32,
    pub h: i32,
}

/// Memory for a picture: its handle and its pixels
fn create_pixels(w: i32, h: i32) -> Result<(u64, &'static mut [u32])> {
    let bytes = w as u64 * h as u64 * 4;
    let memory = create_memory(bytes)?;
    match map_memory(memory, bytes) {
        Ok(p) => Ok((memory, unsafe { core::slice::from_raw_parts_mut(p as *mut u32, (w * h) as usize) })),
        Err(e) => {
            close(memory)?;
            Err(e)
        }
    }
}

impl Window {
    /// A window of fixed size
    pub fn open(title: &str, w: i32, h: i32) -> Result<Self> {
        Self::open_with(title, w, h, 0)
    }
    /// `options` are those of `gui::OPEN`, such as `gui::HOVER`.
    pub fn open_with(title: &str, w: i32, h: i32, options: u64) -> Result<Self> {
        let server = connect(gui::SERVER)?;
        let (memory, pixels) = create_pixels(w, h)?;
        let (events, writer) = pipe()?;
        let mut name = String::from(title).into_bytes();
        let len = name.len();
        let mut m = message(gui::OPEN, [w as u64, h as u64, options], &mut name, len);
        m.handles = [memory, writer];
        call(server, &mut m, FOREVER)?;
        close(memory)?;
        close(writer)?;
        if m.op != 0 {
            return Err(Errno::from_raw(m.op as i64).unwrap_or(Errno::Invalid));
        }
        Ok(Self { server, id: m.args[0], events, pixels, unsent: Cell::new(NO_HANDLE), w, h })
    }
    /// Answer `Event::Resize`: gives the window this size and an empty canvas,
    /// or leaves it as it is if there is not enough memory. Then draw all of it
    /// and call `present`. Until then, the desktop shows the old picture.
    pub fn resize(&mut self, w: u16, h: u16) {
        let (w, h) = (w as i32, h as i32);
        let Ok((memory, pixels)) = create_pixels(w, h) else {
            // This is an answer, too: the desktop goes on to offer other sizes.
            let _ = self.ask(gui::RESIZE, [0; 2], NO_HANDLE, &mut [], 0);
            return;
        };
        let old = core::mem::replace(&mut self.pixels, pixels);
        let _ = unsafe { unmap_memory(old.as_mut_ptr() as *mut u8) };
        let _ = close(self.unsent.replace(memory));
        (self.w, self.h) = (w, h);
    }
    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas::new(self.pixels, self.w, self.h)
    }
    /// Send the first `len` bytes of `data`. The answer replaces them; returns
    /// its length.
    fn ask(&self, op: u32, args: [u64; 2], handle: u64, data: &mut [u8], len: usize) -> Result<usize> {
        let mut m = message(op, [self.id, args[0], args[1]], data, len);
        m.handles[0] = handle;
        if call(self.server, &mut m, FOREVER).is_err() {
            exit(0); // the desktop is gone
        }
        match m.op {
            0 => Ok(m.len as usize),
            e => Err(Errno::from_raw(e as i64).unwrap_or(Errno::Invalid)),
        }
    }
    fn tell(&self, op: u32, text: &str) {
        let mut data = String::from(text).into_bytes();
        let len = data.len();
        let _ = self.ask(op, [0; 2], NO_HANDLE, &mut data, len);
    }
    /// Show what has been drawn.
    pub fn present(&self) {
        let memory = self.unsent.get();
        if memory == NO_HANDLE {
            self.tell(gui::PRESENT, "");
        } else if self.ask(gui::RESIZE, [self.w as u64, self.h as u64], memory, &mut [], 0).is_ok() {
            let _ = close(self.unsent.replace(NO_HANDLE));
        }
    }
    /// What the pointer looks like over this window: one of `gui::shape`.
    pub fn set_pointer(&self, shape: u64) {
        let _ = self.ask(gui::POINTER, [shape, 0], NO_HANDLE, &mut [], 0);
    }
    /// `menus` is in the form that `gui::MENU` describes.
    pub fn set_menus(&self, menus: &str) -> Result<()> {
        if menus.len() > MAX_MESSAGE {
            return Err(Errno::TooBig);
        }
        self.ask(gui::MENU, [0; 2], NO_HANDLE, &mut String::from(menus).into_bytes(), menus.len()).map(drop)
    }
    pub fn set_title(&self, title: &str) {
        self.tell(gui::TITLE, title);
    }
    /// Put text into the clipboard, at most `MAX_MESSAGE` bytes. Only the
    /// program that has the keyboard may use the clipboard.
    pub fn copy(&self, text: &str) -> Result<()> {
        if text.len() > MAX_MESSAGE {
            return Err(Errno::TooBig);
        }
        self.ask(gui::COPY, [0; 2], NO_HANDLE, &mut String::from(text).into_bytes(), text.len()).map(drop)
    }
    /// The clipboard's text; empty if nothing has been copied yet
    pub fn paste(&self) -> Result<String> {
        let mut data = vec![0; MAX_MESSAGE];
        let len = self.ask(gui::PASTE, [0; 2], NO_HANDLE, &mut data, 0)?;
        data.truncate(len);
        String::from_utf8(data).map_err(|_| Errno::Invalid)
    }
    /// Give the window menus, in the form that `gui::MENU` describes. Choosing an
    /// item arrives as `Event::Menu`.
    pub fn set_menus(&self, menus: &str) -> Result<()> {
        if menus.len() > MAX_MESSAGE {
            return Err(Errno::TooBig);
        }
        self.ask(gui::MENU, [0; 2], NO_HANDLE, &mut String::from(menus).into_bytes(), menus.len()).map(drop)
    }
    /// For `poll`
    pub fn events_fd(&self) -> u64 {
        self.events
    }
    /// The next event, or None after `timeout_ms`. Ends the program if the
    /// desktop is gone.
    pub fn event(&self, timeout_ms: u64) -> Option<Event> {
        if poll(&mut [PollItem { fd: self.events, ready: 0 }], timeout_ms) != Ok(1) {
            return None;
        }
        let mut raw = [0; gui::EVENT_SIZE];
        // Events are written whole, so they arrive whole.
        let event = match read(self.events, &mut raw) {
            Ok(gui::EVENT_SIZE) => Event::from_bytes(raw),
            _ => exit(0),
        };
        if let Some(Event::Hover { .. }) = event {
            self.tell(gui::NEXT_HOVER, "");
        }
        event
    }
}
