//! The desktop: owns the screen, combines the windows of all programs into one
//! picture, and sends keyboard and mouse events to the right one.
//!
//! Each window is shared memory that its program draws into. The desktop never
//! waits for a program: events go through a pipe that is simply skipped when
//! full, and requests are answered at once.
#![no_std]
#![no_main]
extern crate alloc;
mod keymap;

use alloc::{format, string::String, vec, vec::Vec};
use keymap::Keymap;
use user::ui::{color, key, rect, Canvas, Event, Rect, ALT, CH, CTRL, CW, SHIFT};
use user::*;

entry!(main);

const TITLE_H: i32 = 24;
const PANEL_H: i32 = 32;
const APPS: [(&str, &str); 5] = [
    ("Terminal", "/bin/terminal"),
    ("Editor", "/bin/editor"),
    ("Files", "/bin/files"),
    ("Calculator", "/bin/calculator"),
    ("Monitor", "/bin/monitor"),
];
/// Opens the menu with everything that is installed
const MENU: &str = "Apps";
const MENU_W: i32 = 260;
const MENU_ROW: i32 = 28;
const MENU_MAX: usize = 20;
const SHUT_DOWN: &str = "Shut down";
const CONFIRM: &str = "Really?";
const MAX_WINDOWS: usize = 32;

/// # outline, . inside
const POINTER: [&str; 16] = [
    "#", "##", "#.#", "#..#", "#...#", "#....#", "#.....#", "#......#", "#.......#", "#........#", "#.....#####",
    "#..#..#", "#.# #..#", "##  #..#", "#    #..#", "     ##",
];

struct Window {
    id: u64,
    pid: u64,
    title: String,
    /// The program's part, without title bar
    at: Rect,
    pixels: *mut u8,
    events: u64,
}

impl Window {
    fn outer(&self) -> Rect {
        rect(self.at.x - 1, self.at.y - TITLE_H, self.at.w + 2, self.at.h + TITLE_H + 1)
    }
    fn close_button(&self) -> Rect {
        rect(self.at.x + self.at.w - TITLE_H, self.at.y - TITLE_H, TITLE_H, TITLE_H)
    }
    /// False if the program does not keep up.
    fn send(&self, e: Event) -> bool {
        try_write(self.events, &e.to_bytes()) != Err(Errno::Full)
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { unmap_memory(self.pixels) };
        let _ = close(self.events);
    }
}

#[derive(Clone, Copy)]
enum Grab {
    /// Window id, and the pointer's position relative to the window
    Move(u64, i32, i32),
    /// The program receives the motion.
    Inside(u64),
}

struct Desktop {
    screen: Rect,
    stride: usize,
    memory: *mut u32,
    /// The picture is put together here, then copied, so it does not flicker.
    back: Vec<u32>,
    damage: Rect,
    /// Bottom to top. The top one has the keyboard.
    windows: Vec<Window>,
    next_id: u64,
    pointer: (i32, i32),
    button: bool,
    grab: Option<Grab>,
    mods: u16,
    alt_gr: bool,
    keymap: Keymap,
    clock: String,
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
        damage: screen,
        windows: Vec::new(),
        next_id: 1,
        pointer: (screen.w / 2, screen.h / 2),
        button: false,
        grab: None,
        mods: 0,
        alt_gr: false,
        keymap: Keymap::new(layout),
        clock: String::new(),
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
    while !d.done {
        d.tick();
        d.render();
        d.describe();
        let mut items = vec![PollItem { fd: server, ready: 0 }];
        items.extend(input.iter().map(|&fd| PollItem { fd, ready: 0 }));
        let first_window = items.len();
        items.extend(d.windows.iter().map(|w| PollItem { fd: w.events, ready: 0 }));
        poll(&mut items, 500).unwrap();

        // The pipe of a program that has ended
        let gone: Vec<u64> =
            items[first_window..].iter().zip(&d.windows).filter(|(i, _)| i.ready != 0).map(|(_, w)| w.id).collect();
        gone.into_iter().for_each(|id| d.remove(id));
        if let Ok(fd) = input {
            if items[1].ready != 0 {
                d.read_input(fd);
            }
        }
        d.serve(server);
        reap();
    }
    0
}

/// The installer, and what it has installed in /disk/apps
fn installed_apps() -> Vec<(String, String)> {
    let mut all = vec![("Installer".into(), "/bin/installer".into())];
    for (id, is_dir, _) in list_dir("/disk/apps").unwrap_or_default() {
        // An application without manifest was not installed completely.
        let Ok(manifest) = read_text(&format!("/disk/apps/{id}/manifest")) else { continue };
        let name = manifest.lines().find_map(|l| l.strip_prefix("name = ")).unwrap_or(&id);
        let hidden = manifest.lines().any(|l| l == "menu = no");
        if is_dir && !hidden && all.len() < MENU_MAX {
            let slot = manifest.lines().find_map(|l| l.strip_prefix("slot = ")).unwrap_or("a");
            all.push((name.into(), format!("/disk/apps/{id}/{slot}/{id}")));
        }
    }
    all
}

impl Desktop {
    fn discard_old_input(&self, input: &Result<u64>) {
        let Ok(fd) = *input else { return };
        let mut buf = [0; 8192];
        while poll(&mut [PollItem { fd, ready: 0 }], 0) == Ok(1) && read(fd, &mut buf).is_ok_and(|n| n > 0) {}
    }
    fn tick(&mut self) {
        let now = read_text("/dev/clock").unwrap_or_default();
        // "2027-01-01 13:05:09": show hours and minutes
        let now = now.get(11..16).unwrap_or("");
        if now != self.clock {
            self.clock = now.into();
            self.redraw(self.panel());
        }
        if self.confirm_until != 0 && uptime_ms() > self.confirm_until {
            self.confirm_until = 0;
            self.redraw(self.panel());
        }
    }

    /// Tell tests what is where: one line with tabs between the items.
    fn describe(&mut self) {
        let Some((last, when)) = &self.trace else { return };
        let now = uptime_ms();
        let mut line = String::from("scene:");
        let mut add = |kind: &str, r: Rect, name: &str| {
            line += &format!("\t{kind} {} {} {} {} {name}", r.x, r.y, r.w, r.h);
        };
        self.windows.iter().for_each(|w| add("window", w.at, &w.title));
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

    fn serve(&mut self, server: u64) {
        let mut buf = [0; 256];
        // Bounded, so that a busy program cannot keep us from the mouse.
        for _ in 0..64 {
            let mut m = message(0, [0; 3], &mut buf, 0);
            m.accept = 2;
            let token = match receive(server, &mut m, 0) {
                Ok(t) => t,
                Err(Errno::TooBig) => {
                    // Make room for the oversized request, to refuse it.
                    let mut big = vec![0; MAX_MESSAGE];
                    let mut m = message(0, [0; 3], &mut big, 0);
                    if let Ok(t) = receive(server, &mut m, 0) {
                        m = message(Errno::TooBig as u32, [0; 3], &mut big, 0);
                        let _ = reply(server, t, &m);
                    }
                    continue;
                }
                Err(_) => break,
            };
            let text = String::from_utf8_lossy(&buf[..m.len as usize]).into_owned();
            let result = self.request(&m, text);
            m.len = 0;
            m.handles = [NO_HANDLE; 2];
            match result {
                Ok(v) => (m.op, m.args[0]) = (0, v),
                Err(e) => m.op = e as u32,
            }
            let _ = reply(server, token, &m);
        }
    }

    fn request(&mut self, m: &Message, text: String) -> Result<u64> {
        if m.op == gui::OPEN {
            let [memory, events] = m.handles;
            let result = self.open_window(m, text);
            let _ = close(memory);
            if result.is_err() {
                let _ = close(events);
            }
            return result;
        }
        for &h in m.handles.iter().filter(|&&h| h != NO_HANDLE) {
            let _ = close(h);
        }
        // Programs can only refer to their own windows.
        let w = self.windows.iter_mut().find(|w| w.id == m.args[0] && w.pid == m.sender).ok_or(Errno::NotFound)?;
        let (id, area) = (w.id, w.at);
        match m.op {
            gui::PRESENT => self.redraw(area),
            gui::TITLE => {
                w.title = text;
                let outer = w.outer();
                self.redraw(outer);
            }
            gui::CLOSE => self.remove(id),
            _ => return Err(Errno::Invalid),
        }
        Ok(0)
    }

    fn open_window(&mut self, m: &Message, title: String) -> Result<u64> {
        let ([w, h, _], [memory, events]) = (m.args, m.handles);
        if w == 0 || h == 0 || w > gui::MAX_WIDTH || h > gui::MAX_HEIGHT || events == NO_HANDLE {
            return Err(Errno::Invalid);
        }
        if self.windows.len() >= MAX_WINDOWS {
            return Err(Errno::Quota);
        }
        // Only a pipe accepts an event; anything else is refused here.
        try_write(events, &Event::Focus(true).to_bytes())?;
        let pixels = map_memory(memory, w * h * 4)?;
        let (w, h) = (w as i32, h as i32);
        // The first of a few staggered places that no other window is in
        let (right, bottom) = (self.screen.w - w - 1, self.panel().y - h - 1);
        let place = |i: i32| ((60 + i * 56).min(right).max(1), (50 + i * 28).min(bottom).max(TITLE_H));
        let free = |&(x, y): &(i32, i32)| !self.windows.iter().any(|w| (w.at.x, w.at.y) == (x, y));
        let (x, y) = (0..8).map(place).find(free).unwrap_or(place(0));
        if let Some(old) = self.windows.last() {
            old.send(Event::Focus(false));
            let outer = old.outer();
            self.redraw(outer);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.windows.push(Window { id, pid: m.sender, title, at: rect(x, y, w, h), pixels, events });
        self.redraw(self.windows.last().unwrap().outer());
        self.redraw(self.panel());
        Ok(id)
    }

    fn remove(&mut self, id: u64) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        let was_top = i + 1 == self.windows.len();
        let outer = self.windows.remove(i).outer();
        self.redraw(outer);
        if let (true, Some(top)) = (was_top, self.windows.last()) {
            top.send(Event::Focus(true));
            let outer = top.outer();
            self.redraw(outer);
        }
    }

    fn raise(&mut self, id: u64) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        if i + 1 == self.windows.len() {
            return;
        }
        let old = self.windows.last().unwrap();
        old.send(Event::Focus(false));
        let outer = old.outer();
        self.redraw(outer);
        let w = self.windows.remove(i);
        w.send(Event::Focus(true));
        self.redraw(w.outer());
        self.windows.push(w);
    }

    // --- Keyboard and mouse

    fn read_input(&mut self, fd: u64) {
        let mut buf = [0; InputEvent::SIZE * 64];
        let n = read(fd, &mut buf).unwrap_or(0);
        for e in buf[..n].chunks_exact(InputEvent::SIZE) {
            let e = InputEvent::from_bytes(e.try_into().unwrap());
            match e.kind {
                InputEvent::KEY => self.key(e.x as u16, e.state != 0),
                InputEvent::MOUSE => self.mouse(e),
                _ => {}
            }
        }
    }

    fn key(&mut self, code: u16, pressed: bool) {
        let bit = match code {
            0x2A | 0x36 => SHIFT,
            0x1D | 0x9D => CTRL,
            0x38 => ALT,
            0xB8 => {
                self.alt_gr = pressed;
                return;
            }
            _ => 0,
        };
        if bit != 0 {
            self.mods = if pressed { self.mods | bit } else { self.mods & !bit };
            return;
        }
        if !pressed {
            return;
        }
        if self.mods & ALT != 0 && code == key::TAB {
            if let Some(w) = self.windows.first() {
                self.raise(w.id);
            }
            return;
        }
        if self.mods & ALT != 0 && code == 0x3E {
            // Alt+F4
            self.ask_to_close(self.windows.last().map_or(0, |w| w.id));
            return;
        }
        let ch = self.keymap.press(code, self.mods, self.alt_gr);
        if let Some(w) = self.windows.last() {
            w.send(Event::Key { code, ch, mods: self.mods });
        }
    }

    fn ask_to_close(&mut self, id: u64) {
        let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
        if !w.send(Event::Close) {
            // It has not looked at its events for a long time.
            println!("desktop: ending {} (pid {}), which does not respond", w.title, w.pid);
            let _ = kill(w.pid);
        }
    }

    fn mouse(&mut self, e: InputEvent) {
        self.redraw(self.pointer_area());
        self.pointer.0 = (self.pointer.0 + e.x as i32).clamp(0, self.screen.w - 1);
        self.pointer.1 = (self.pointer.1 + e.y as i32).clamp(0, self.screen.h - 1);
        self.redraw(self.pointer_area());
        let (x, y) = self.pointer;
        let button = e.state & 1 != 0;
        let changed = button != self.button;
        self.button = button;
        if button && changed {
            self.click(x, y);
        } else if let Some(grab) = self.grab {
            self.drag(grab, x, y, button);
            if !button {
                self.grab = None;
            }
        }
        if e.wheel != 0 {
            if let Some(w) = self.windows.iter().rev().find(|w| w.outer().contains(x, y)) {
                w.send(Event::Wheel { by: e.wheel, x: (x - w.at.x) as i16, y: (y - w.at.y) as i16 });
            }
        }
    }

    fn drag(&mut self, grab: Grab, x: i32, y: i32, button: bool) {
        match grab {
            Grab::Move(id, dx, dy) => {
                let bottom = self.panel().y;
                let width = self.screen.w;
                let Some(w) = self.windows.iter_mut().find(|w| w.id == id) else { return };
                let old = w.outer();
                // Keep a part of the title bar within reach.
                w.at.x = (x - dx).clamp(60 - w.at.w, width - 60);
                w.at.y = (y - dy).clamp(TITLE_H, bottom);
                let new = w.outer();
                if new != old {
                    self.redraw(old);
                    self.redraw(new);
                }
            }
            Grab::Inside(id) => {
                let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
                let (x, y) = ((x - w.at.x) as i16, (y - w.at.y) as i16);
                w.send(if button { Event::Drag { x, y } } else { Event::Up { x, y } });
            }
        }
    }

    fn start(&self, program: &str) {
        if let Err(e) = spawn(program, "") {
            println!("desktop: cannot start {program}: {e:?}");
        }
    }

    fn click(&mut self, x: i32, y: i32) {
        // Any click closes the menu.
        let menu_area = self.menu_area();
        if let Some(menu) = self.menu.take() {
            self.redraw(menu_area);
            if menu_area.contains(x, y) {
                if let Some((_, program)) = menu.get(((y - menu_area.y) / MENU_ROW) as usize) {
                    self.start(program);
                }
                return;
            }
            if self.menu_button().contains(x, y) {
                return;
            }
        }
        if self.panel().contains(x, y) {
            for (r, (_, program)) in self.app_buttons() {
                if r.contains(x, y) {
                    self.start(program);
                }
            }
            if self.menu_button().contains(x, y) {
                self.menu = Some(installed_apps());
                self.redraw(self.menu_area());
            }
            if self.power_button().contains(x, y) {
                if self.confirm_until != 0 {
                    self.done = true;
                }
                self.confirm_until = uptime_ms() + 3000;
                self.redraw(self.panel());
            }
            return;
        }
        let Some(w) = self.windows.iter().rev().find(|w| w.outer().contains(x, y)) else { return };
        let (id, at, close) = (w.id, w.at, w.close_button());
        self.raise(id);
        if close.contains(x, y) {
            self.ask_to_close(id);
        } else if at.contains(x, y) {
            self.grab = Some(Grab::Inside(id));
            self.windows.last().unwrap().send(Event::Down { x: (x - at.x) as i16, y: (y - at.y) as i16 });
        } else {
            self.grab = Some(Grab::Move(id, x - at.x, y - at.y));
        }
    }

    // --- Drawing

    fn panel(&self) -> Rect {
        rect(0, self.screen.h - PANEL_H, self.screen.w, PANEL_H)
    }
    fn app_buttons(&self) -> impl Iterator<Item = (Rect, (&'static str, &'static str))> {
        let y = self.panel().y;
        let mut x = 4;
        APPS.into_iter().map(move |app| {
            let r = rect(x, y + 4, app.0.len() as i32 * CW + 20, PANEL_H - 8);
            x += r.w + 4;
            (r, app)
        })
    }
    fn menu_button(&self) -> Rect {
        let last = self.app_buttons().last().unwrap().0;
        rect(last.x + last.w + 16, last.y, MENU.len() as i32 * CW + 20, last.h)
    }
    fn menu_area(&self) -> Rect {
        let h = self.menu.as_ref().map_or(0, |m| m.len() as i32 * MENU_ROW);
        rect(self.menu_button().x, self.panel().y - h, MENU_W, h)
    }
    fn power_button(&self) -> Rect {
        let w = SHUT_DOWN.len() as i32 * CW + 20;
        rect(self.screen.w - w - 4, self.panel().y + 4, w, PANEL_H - 8)
    }
    fn pointer_area(&self) -> Rect {
        rect(self.pointer.0, self.pointer.1, 11, POINTER.len() as i32)
    }
    fn redraw(&mut self, r: Rect) {
        self.damage = self.damage.union(r.intersect(self.screen));
    }

    fn render(&mut self) {
        let area = core::mem::take(&mut self.damage);
        if area.is_empty() {
            return;
        }
        let mut back = core::mem::take(&mut self.back);
        let mut whole = Canvas::new(&mut back, self.screen.w, self.screen.h);
        let c = &mut whole.clipped(area);

        for y in area.y..area.y + area.h {
            // From a dark green at the top to a lighter one
            let t = (y * 64 / self.screen.h) as u32;
            c.fill(rect(area.x, y, area.w, 1), (0x12 + t / 3) << 16 | (0x3A + t) << 8 | (0x36 + t * 2 / 3));
        }
        for (i, w) in self.windows.iter().enumerate() {
            let (outer, top) = (w.outer(), i + 1 == self.windows.len());
            if outer.intersect(area).is_empty() {
                continue;
            }
            let (bar, ink) = if top { (color::ACCENT, 0xFFFFFF) } else { (color::PANEL, color::FAINT) };
            c.fill(rect(outer.x, outer.y, outer.w, TITLE_H), bar);
            c.frame(outer, if top { color::ACCENT } else { color::LINE });
            let close = w.close_button();
            let room = rect(outer.x + 10, outer.y, close.x - outer.x - 14, TITLE_H);
            c.clipped(room).text(room.x, room.y + (TITLE_H - CH) / 2, &w.title, ink);
            c.text(close.x + 8, close.y + (TITLE_H - CH) / 2, "×", ink);
            unsafe { c.copy(w.at, w.pixels as *const u32) };
        }

        let panel = self.panel();
        c.fill(panel, color::PAPER);
        c.fill(rect(panel.x, panel.y, panel.w, 1), color::LINE);
        for (r, (name, _)) in self.app_buttons() {
            c.button(r, name, false);
        }
        c.button(self.menu_button(), MENU, self.menu.is_some());
        if let Some(menu) = &self.menu {
            let area = self.menu_area();
            c.fill(area, color::PAPER);
            c.frame(area, color::LINE);
            for (i, (name, _)) in menu.iter().enumerate() {
                let y = area.y + i as i32 * MENU_ROW;
                let row = rect(area.x + 12, y, area.w - 24, MENU_ROW);
                c.clipped(row).text(row.x, y + (MENU_ROW - CH) / 2, name, color::INK);
            }
        }
        let asking = self.confirm_until != 0;
        let power = self.power_button();
        c.button(power, if asking { CONFIRM } else { SHUT_DOWN }, asking);
        c.text(power.x - 56, panel.y + (PANEL_H - CH) / 2, &self.clock, color::INK);

        for (dy, line) in POINTER.iter().enumerate() {
            for (dx, b) in line.bytes().enumerate() {
                let ink = match b {
                    b'#' => 0,
                    b'.' => 0xFFFFFF,
                    _ => continue,
                };
                c.fill(rect(self.pointer.0 + dx as i32, self.pointer.1 + dy as i32, 1, 1), ink);
            }
        }

        for y in area.y..area.y + area.h {
            let row = &back[(y * self.screen.w + area.x) as usize..][..area.w as usize];
            unsafe {
                let to = self.memory.add(y as usize * self.stride + area.x as usize);
                core::ptr::copy_nonoverlapping(row.as_ptr(), to, row.len());
            }
        }
        self.back = back;
    }
}
