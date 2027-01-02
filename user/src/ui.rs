//! Windows on the desktop.
use crate::*;
use alloc::{string::String, vec};
pub use abi::gui::{Event, ALT, CTRL, SHIFT};
pub use canvas::*;

pub struct Window {
    server: u64,
    id: u64,
    events: u64,
    pixels: &'static mut [u32],
    pub w: i32,
    pub h: i32,
}

impl Window {
    /// A window of fixed size
    pub fn open(title: &str, w: i32, h: i32) -> Result<Self> {
        Self::open_with(title, w, h, 0)
    }
    /// `options` are those of `gui::OPEN`, such as `gui::HOVER`.
    pub fn open_with(title: &str, w: i32, h: i32, options: u64) -> Result<Self> {
        let server = connect(gui::SERVER)?;
        let bytes = w as u64 * h as u64 * 4;
        let memory = create_memory(bytes)?;
        let pixels = map_memory(memory, bytes)? as *mut u32;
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
        let pixels = unsafe { core::slice::from_raw_parts_mut(pixels, (w * h) as usize) };
        Ok(Self { server, id: m.args[0], events, pixels, w, h })
    }
    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas::new(self.pixels, self.w, self.h)
    }
    /// Send the first `len` bytes of `data`. The answer replaces them; returns
    /// its length.
    fn ask(&self, op: u32, data: &mut [u8], len: usize) -> Result<usize> {
        let mut m = message(op, [self.id, 0, 0], data, len);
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
        let _ = self.ask(op, &mut data, len);
    }
    /// Show what has been drawn.
    pub fn present(&self) {
        self.tell(gui::PRESENT, "");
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
        self.ask(gui::COPY, &mut String::from(text).into_bytes(), text.len()).map(drop)
    }
    /// The clipboard's text; empty if nothing has been copied yet
    pub fn paste(&self) -> Result<String> {
        let mut data = vec![0; MAX_MESSAGE];
        let len = self.ask(gui::PASTE, &mut data, 0)?;
        data.truncate(len);
        String::from_utf8(data).map_err(|_| Errno::Invalid)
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

/// Requests for programs that change their size or have menus. The desktop may
/// not know all of them yet, and then the window stays as it is.
impl Window {
    /// The answer to `Event::Resize`. The window has new, empty pixels then, so
    /// draw it again.
    pub fn resize(&mut self, w: i32, h: i32) -> Result<()> {
        let bytes = w as u64 * h as u64 * 4;
        let memory = create_memory(bytes)?;
        let result = map_memory(memory, bytes).and_then(|new| {
            let sent = self.request(gui::RESIZE, [w as u64, h as u64], "", memory);
            if sent.is_err() {
                let _ = unsafe { unmap_memory(new) };
            }
            sent.map(|_| new)
        });
        close(memory)?;
        let new = unsafe { core::slice::from_raw_parts_mut(result? as *mut u32, (w * h) as usize) };
        let old = core::mem::replace(&mut self.pixels, new);
        (self.w, self.h) = (w, h);
        unsafe { unmap_memory(old.as_mut_ptr() as *mut u8) }
    }
    /// `menus` is in the form that `gui::MENU` describes.
    pub fn set_menus(&self, menus: &str) -> Result<()> {
        if menus.len() > MAX_MESSAGE {
            return Err(Errno::TooBig);
        }
        self.request(gui::MENU, [0; 2], menus, NO_HANDLE)
    }
    /// One of `gui::shape`
    pub fn set_pointer(&self, shape: u64) -> Result<()> {
        self.request(gui::POINTER, [shape, 0], "", NO_HANDLE)
    }
    fn request(&self, op: u32, [a, b]: [u64; 2], text: &str, handle: u64) -> Result<()> {
        let mut data = String::from(text).into_bytes();
        let len = data.len();
        let mut m = message(op, [self.id, a, b], &mut data, len);
        m.handles[0] = handle;
        if call(self.server, &mut m, FOREVER).is_err() {
            exit(0); // the desktop is gone
        }
        if m.op == 0 { Ok(()) } else { Err(Errno::from_raw(m.op as i64).unwrap_or(Errno::Invalid)) }
    }
}
