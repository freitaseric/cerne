//! The desktop: owns the screen, combines the windows of all programs into one
//! picture, and sends keyboard and mouse events to the right one.
//!
//! Each window is shared memory that its program draws into. The desktop never
//! waits for a program: events go through a pipe that is simply skipped when
//! full, and requests are answered at once.
#![no_std]
#![no_main]
extern crate alloc;
mod dock;
mod draw;
mod input;
mod keymap;
mod menu;
mod motion;
mod windows;

use alloc::{format, string::String, vec, vec::Vec};
use dock::{CONFIRM, SHUT_DOWN};
use keymap::Keymap;
use menu::{MENU, MENU_ROW};
use user::ui::{rect, Rect};
use user::*;
use windows::{Grab, Window};

entry!(main);

struct Desktop {
    screen: Rect,
    stride: usize,
    memory: *mut u32,
    /// The picture is put together here, then copied, so it does not flicker.
    back: Vec<u32>,
    /// What has to be drawn again: parts that do not overlap
    damage: Vec<Rect>,
    /// Bottom to top
    windows: Vec<Window>,
    /// The id of the window that has the keyboard
    keyboard: Option<u64>,
    /// A window that has been closed and is fading away
    ghost: Option<Window>,
    /// When the animations go on
    next_frame: u64,
    next_id: u64,
    pointer: (i32, i32),
    /// Mouse buttons that are down, as in `InputEvent::state`
    buttons: u8,
    grab: Option<Grab>,
    /// What the window that is being moved will fill, if it is let go here
    target: Option<Rect>,
    /// The last click on a title bar: the window's id and the time
    bar_click: (u64, u64),
    /// One of `gui::shape`
    pointer_shape: u64,
    /// The window whose buttons the pointer is over
    hovered: Option<u64>,
    mods: u16,
    alt_gr: bool,
    keymap: Keymap,
    clock: String,
    clipboard: String,
    /// (name, program) of the entries, while the menu is open
    menu: Option<Vec<(String, String)>>,
    /// What was last written to the log and when, if tests have asked for it
    trace: Option<(String, u64)>,
    /// Time until which a second click shuts down
    confirm_until: u64,
    done: bool,
}

fn main(_: &str) -> i64 {
    let Ok((info, fd)) = display() else { return 2 };
    let bytes = info.stride as u64 * info.height as u64 * 4;
    let memory = map_memory(fd, bytes).unwrap() as *mut u32;
    let server = listen(gui::SERVER).unwrap();
    let options = read_text("/sys/options").unwrap_or_default();
    let layout = options.split_whitespace().find_map(|o| o.strip_prefix("keymap=")).unwrap_or("us");
    let screen = rect(0, 0, info.width as i32, info.height as i32);
    let mut d = Desktop {
        screen,
        stride: info.stride as usize,
        memory,
        back: vec![0; (info.width * info.height) as usize],
        damage: vec![screen],
        windows: Vec::new(),
        keyboard: None,
        ghost: None,
        next_frame: 0,
        next_id: 1,
        pointer: (screen.w / 2, screen.h / 2),
        buttons: 0,
        grab: None,
        target: None,
        bar_click: (0, 0),
        pointer_shape: gui::shape::ARROW,
        hovered: None,
        mods: 0,
        alt_gr: false,
        keymap: Keymap::new(layout),
        clock: String::new(),
        clipboard: String::new(),
        menu: None,
        trace: options.split_whitespace().any(|o| o == "trace").then(|| (String::new(), 0)),
        confirm_until: 0,
        done: false,
    };
    println!("desktop: {}x{}, keymap {layout}", info.width, info.height);

    let input = open("/dev/input", O_READ);
    if input.is_err() {
        println!("desktop: no keyboard or mouse");
    }
    d.discard_old_input(&input);
    let mut buf = vec![0; MAX_MESSAGE];
    while !d.done {
        d.tick();
        // Those whose pipes were full might have room now.
        d.windows.iter_mut().for_each(Window::send_size);
        d.animate();
        d.update_looks();
        d.render();
        d.describe();
        let mut items = vec![PollItem { fd: server, ready: 0 }];
        items.extend(input.iter().map(|&fd| PollItem { fd, ready: 0 }));
        let first_window = items.len();
        items.extend(d.windows.iter().map(|w| PollItem { fd: w.events, ready: 0 }));
        poll(&mut items, d.patience()).unwrap();

        // The pipe of a program that has ended
        let gone: Vec<u64> =
            items[first_window..].iter().zip(&d.windows).filter(|(i, _)| i.ready != 0).map(|(_, w)| w.id).collect();
        gone.into_iter().for_each(|id| d.remove(id));
        if let Ok(fd) = input {
            if items[1].ready != 0 {
                d.read_input(fd);
            }
        }
        d.serve(server, &mut buf);
        reap();
    }
    0
}

impl Desktop {
    /// Tell tests what is where: one line with tabs between the items. Only
    /// once nothing moves any more.
    fn describe(&mut self) {
        if self.is_moving() {
            return;
        }
        let Some((last, when)) = &self.trace else { return };
        let now = uptime_ms();
        let mut line = String::from("scene:");
        let mut add = |kind: &str, r: Rect, name: &str| {
            line += &format!("\t{kind} {} {} {} {} {name}", r.x, r.y, r.w, r.h);
        };
        for w in &self.windows {
            add(if w.minimized { "minimized" } else { "window" }, w.at, &w.title);
            if !w.minimized && w.title_height() > 0 {
                for (r, what) in w.buttons().into_iter().zip(["close", "minimize", "zoom"]) {
                    add("button", r, &format!("{what} {}", w.title));
                }
            }
        }
        self.minimized_buttons().for_each(|(r, w)| add("button", r, &format!("restore {}", w.title)));
        self.app_buttons().for_each(|(r, (name, _))| add("button", r, name));
        add("button", self.menu_button(), MENU);
        let area = self.menu_area();
        for (i, (name, _)) in self.menu.iter().flatten().enumerate() {
            add("button", rect(area.x, area.y + i as i32 * MENU_ROW, area.w, MENU_ROW), name);
        }
        add("button", self.power_button(), if self.confirm_until != 0 { CONFIRM } else { SHUT_DOWN });
        line += "\tend\n";
        // Repeated, because another program's output can get in between.
        if *last != line || now - when > 2000 {
            let _ = write_all(1, line.as_bytes());
            self.trace = Some((line, now));
        }
    }

    // --- Requests from programs

    fn serve(&mut self, server: u64, buf: &mut [u8]) {
        // Bounded, so that a busy program cannot keep us from the mouse.
        for _ in 0..64 {
            let mut m = message(0, [0; 3], buf, 0);
            m.accept = 2;
            let Ok(token) = receive(server, &mut m, 0) else { break };
            let result = self.request(&m, &buf[..m.len as usize]);
            m.len = 0;
            m.handles = [NO_HANDLE; 2];
            match result {
                Ok(v) => {
                    if m.op == gui::PASTE {
                        (m.data, m.len) = (self.clipboard.as_ptr() as u64, self.clipboard.len() as u64);
                    }
                    (m.op, m.args[0]) = (0, v);
                }
                Err(e) => m.op = e as u32,
            }
            let _ = reply(server, token, &m);
        }
    }

    fn request(&mut self, m: &Message, data: &[u8]) -> Result<u64> {
        let too_long = matches!(m.op, gui::OPEN | gui::TITLE) && data.len() > gui::MAX_TITLE;
        if m.op == gui::OPEN && !too_long {
            let [memory, events] = m.handles;
            let result = self.open_window(m, String::from_utf8_lossy(data).into_owned());
            let _ = close(memory);
            if result.is_err() {
                let _ = close(events);
            }
            return result;
        }
        let resized = (m.op == gui::RESIZE).then(|| self.change_pixels(m));
        for &h in m.handles.iter().filter(|&&h| h != NO_HANDLE) {
            let _ = close(h);
        }
        if too_long {
            return Err(Errno::TooBig);
        }
        if let Some(result) = resized {
            return result.map(|()| 0);
        }
        if m.op == gui::NOTIFY {
            return Err(Errno::Invalid); // not there yet
        }
        let has_keyboard = self.focused().is_some_and(|w| w.pid == m.sender);
        // Programs can only refer to their own windows.
        let w = self.windows.iter_mut().find(|w| w.id == m.args[0] && w.pid == m.sender).ok_or(Errno::NotFound)?;
        let id = w.id;
        match m.op {
            gui::PRESENT => self.redraw_content(id),
            gui::TITLE => {
                w.title = String::from_utf8_lossy(data).into_owned();
                let bar = w.outer();
                let area = if w.minimized { self.panel() } else { rect(bar.x, bar.y, bar.w, windows::TITLE_H) };
                self.redraw(area);
            }
            gui::POINTER => self.set_shape(id, m.args[1])?,
            gui::CLOSE => self.remove(id),
            gui::NEXT_HOVER => w.next_hover(),
            gui::COPY | gui::PASTE if !has_keyboard => return Err(Errno::Denied),
            // Not made valid, which could make it too long for an answer
            gui::COPY => self.clipboard = core::str::from_utf8(data).map_err(|_| Errno::Invalid)?.into(),
            gui::PASTE => {} // `serve` sends the text.
            _ => return Err(Errno::Invalid),
        }
        Ok(0)
    }
}
