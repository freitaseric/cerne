//! Windows: opening and closing them, their order and size, and the mouse on
//! them.
use super::{dock::DOCK_ROOM, menu::BAR_H, motion::Motion, programs::Program, Desktop};
use alloc::string::String;
use user::ui::{rect, Event, Rect};
use user::*;

pub const TITLE_H: i32 = 28;
const MAX_WINDOWS: usize = 32;
/// The options for windows that this desktop knows
const OPTIONS: u64 = gui::RESIZABLE | gui::NO_TITLE_BAR | gui::HOVER | gui::min_size(u16::MAX, u16::MAX);
/// Even if the program accepts less: room for the buttons
const MIN_W: i32 = 120;
const MIN_H: i32 = 40;
/// Bytes that the pixels of all windows may have. The rest of the 32 MiB that
/// a process gets is for the heap and a window that is just fading away.
const MAX_PIXELS: u64 = 26 << 20;
/// What `Event::Hover` says when the pointer is not over the window
const OUTSIDE: (i16, i16) = (-1, -1);

/// How far from an edge it can be grabbed, outside and inside of the window,
/// and how long the corners are
const EDGE_OUT: i32 = 5;
const EDGE_IN: i32 = 2;
const CORNER: i32 = 16;
/// A window that fills a part of the screen takes this much motion to get off.
const STICKY: i32 = 8;
const DOUBLE_CLICK_MS: u64 = 400;

pub struct Window {
    pub id: u64,
    pub pid: u64,
    pub program: Program,
    pub title: String,
    /// What the program sent with `gui::MENU`, which has been checked
    pub menus: String,
    /// The program's part, without title bar
    pub at: Rect,
    pub pixels: *mut u8,
    /// Width and height of `pixels`. Not that of `at` while the program has yet
    /// to answer `Event::Resize`, or if it never does.
    pub size: (i32, i32),
    pub events: u64,
    pub options: u64,
    /// The size in the last `Event::Resize`. The next one is due after the answer.
    size_sent: (i32, i32),
    size_unanswered: bool,
    /// Where the window was before it filled a part of the screen
    restore: Option<Rect>,
    /// Not on the screen, but in its place in the order
    pub minimized: bool,
    /// What the pointer looks like here, one of `gui::shape`
    shape: u64,
    pub motion: Option<Motion>,
    /// Where the pointer was last: in `Event::Hover`, and really. Another event
    /// is due when the program has read the last one.
    hover_sent: (i16, i16),
    hover: (i16, i16),
    hover_unread: bool,
}

/// What is at some position of a window
#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// Which ones: -1 for left or top, 1 for right or bottom, else 0
    Edge(i32, i32),
    Close,
    Minimize,
    Zoom,
    Bar,
    Inside,
}

impl Window {
    pub fn title_height(&self) -> i32 {
        if self.options & gui::NO_TITLE_BAR == 0 { TITLE_H } else { 0 }
    }
    /// With the title bar
    pub fn outer(&self) -> Rect {
        let title = self.title_height();
        rect(self.at.x, self.at.y - title, self.at.w, self.at.h + title)
    }
    /// All that is drawn of it, including the shadow
    pub fn area(&self) -> Rect {
        match &self.motion {
            Some(m) => m.now.0.shadow(),
            None if self.minimized => Rect::default(),
            None => self.outer().shadow(),
        }
    }
    pub fn resizable(&self) -> bool {
        self.options & gui::RESIZABLE != 0
    }
    fn min_size(&self) -> (i32, i32) {
        let asked = |shift: u32| (self.options >> shift & 0xFFFF) as i32;
        (asked(16).max(MIN_W), asked(32).max(MIN_H))
    }
    /// Close, minimize and zoom
    pub fn buttons(&self) -> [Rect; 3] {
        let o = self.outer();
        [0, 1, 2].map(|i| rect(o.x + 6 + i * 20, o.y, 20, self.title_height()))
    }
    fn part(&self, x: i32, y: i32) -> Option<Part> {
        let o = self.outer();
        if !o.grow(if self.resizable() { EDGE_OUT } else { 0 }).contains(x, y) {
            return None;
        }
        if self.resizable() {
            let side = |at: i32, length: i32, near: i32| (at >= length - near) as i32 - (at < near) as i32;
            let edges = |near: i32| (side(x - o.x, o.w, near), side(y - o.y, o.h, near));
            match (edges(EDGE_IN), edges(CORNER)) {
                ((0, 0), _) => {}
                ((0, dy), (dx, _)) | ((dx, 0), (_, dy)) | ((dx, dy), _) => return Some(Part::Edge(dx, dy)),
            }
        }
        let button = self.buttons().iter().position(|b| b.contains(x, y));
        Some(match button {
            Some(0) => Part::Close,
            Some(1) => Part::Minimize,
            Some(_) => Part::Zoom,
            None if self.at.contains(x, y) => Part::Inside,
            None => Part::Bar,
        })
    }

    /// False if the program does not keep up.
    pub fn send(&self, e: Event) -> bool {
        try_write(self.events, &e.to_bytes()) != Err(Errno::Full)
    }
    fn hover(&mut self, at: (i16, i16)) {
        self.hover = at;
        if self.options & gui::HOVER == 0 || self.hover_unread || at == self.hover_sent {
            return;
        }
        if self.send(Event::Hover { x: at.0, y: at.1 }) {
            (self.hover_sent, self.hover_unread) = (at, true);
        }
    }
    /// The program has read the last `Hover`.
    pub fn next_hover(&mut self) {
        self.hover_unread = false;
        self.hover(self.hover);
    }
    /// Tell the program about its size, unless it knows or is still busy with
    /// an earlier one.
    pub fn send_size(&mut self) {
        let size = (self.at.w, self.at.h);
        if self.resizable() && !self.size_unanswered && size != self.size_sent {
            self.size_unanswered = self.send(Event::Resize { w: size.0 as u16, h: size.1 as u16 });
            if self.size_unanswered {
                self.size_sent = size;
            }
        }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { unmap_memory(self.pixels) };
        let _ = close(self.events);
    }
}

#[derive(Clone, Copy)]
pub enum Grab {
    /// Window id, the pointer's position relative to the window, and where the
    /// window was at first
    Move(u64, i32, i32, Rect),
    /// Window id, its edges as in `Part::Edge`, and where the window and the
    /// pointer were at first
    Resize(u64, (i32, i32), Rect, (i32, i32)),
    /// The program receives the motion.
    Inside(u64),
    /// The pointer is choosing from the open menu.
    Menu,
}

/// The pointer's looks over an edge
fn edge_shape(edge: (i32, i32)) -> u64 {
    match edge {
        (_, 0) => gui::shape::RESIZE_X,
        (0, _) => gui::shape::RESIZE_Y,
        (x, y) if x == y => gui::shape::RESIZE_DOWN,
        _ => gui::shape::RESIZE_UP,
    }
}

impl Desktop {
    /// The part of the screen that windows can fill
    pub fn work_area(&self) -> Rect {
        rect(0, BAR_H, self.screen.w, self.screen.h - BAR_H - DOCK_ROOM)
    }
    /// The window that has the keyboard: the topmost that is not minimized
    pub fn focused(&self) -> Option<&Window> {
        self.windows.iter().rev().find(|w| !w.minimized)
    }
    fn window(&mut self, id: u64) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }
    /// Tell the programs if another window has the keyboard now.
    fn update_focus(&mut self) {
        let new = self.focused().map(|w| w.id);
        let old = core::mem::replace(&mut self.keyboard, new);
        if new == old {
            return;
        }
        for (id, on) in [(old, false), (new, true)] {
            if let Some(w) = self.windows.iter().find(|w| Some(w.id) == id) {
                w.send(Event::Focus(on));
                self.redraw(w.area());
            }
        }
    }

    /// Map the pixels of a window, `id` if it has one already.
    fn map_pixels(&self, memory: u64, w: u64, h: u64, id: u64) -> Result<*mut u8> {
        if w == 0 || h == 0 || w > gui::MAX_WIDTH || h > gui::MAX_HEIGHT {
            return Err(Errno::Invalid);
        }
        let others = self.windows.iter().filter(|w| w.id != id).map(|w| w.size.0 as u64 * w.size.1 as u64).sum::<u64>();
        // Without this limit, there might be no memory left for the desktop itself.
        if (others + w * h + self.back.len() as u64) * 4 > MAX_PIXELS {
            return Err(Errno::Quota);
        }
        map_memory(memory, w * h * 4)
    }

    pub fn open_window(&mut self, m: &Message, title: String) -> Result<u64> {
        let ([w, h, options], [memory, events]) = (m.args, m.handles);
        if events == NO_HANDLE || options & !OPTIONS != 0 || options >> 16 & 0xFFFF > w || options >> 32 > h {
            return Err(Errno::Invalid);
        }
        if self.windows.len() >= MAX_WINDOWS {
            return Err(Errno::Quota);
        }
        // Only a pipe accepts an event; anything else is refused here.
        try_write(events, &Event::Focus(true).to_bytes())?;
        let pixels = self.map_pixels(memory, w, h, 0)?;
        let (w, h) = (w as i32, h as i32);
        let id = self.next_id;
        let program = self.started.iter().find(|s| s.0 == m.sender).map(|s| s.1.clone());
        let program = program.unwrap_or_else(|| Program::of_process(m.sender));
        self.starting = None;
        self.next_id += 1;
        let mut new = Window {
            id, pid: m.sender, program, title, menus: String::new(), at: rect(0, 0, w, h), pixels, size: (w, h), events, options,
            size_sent: (w, h), size_unanswered: false, restore: None, minimized: false, shape: gui::shape::ARROW,
            motion: None, hover_sent: OUTSIDE, hover: OUTSIDE, hover_unread: false,
        };
        // The first of a few staggered places that no other window is in
        let (area, title) = (self.work_area(), new.title_height());
        let (right, bottom) = (area.x + area.w - w, area.y + area.h - h);
        let place = |i: i32| ((60 + i * 56).min(right).max(area.x), (area.y + 50 + i * 28).min(bottom).max(area.y + title));
        let free = |&(x, y): &(i32, i32)| !self.windows.iter().any(|w| (w.at.x, w.at.y) == (x, y));
        (new.at.x, new.at.y) = (0..8).map(place).find(free).unwrap_or(place(0));
        new.appear();
        if let Some(old) = self.focused() {
            old.send(Event::Focus(false));
            self.redraw(old.area());
        }
        self.keyboard = Some(id); // and it knows already
        self.redraw(new.area());
        self.windows.push(new);
        Ok(id)
    }

    pub fn remove(&mut self, id: u64) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        let mut w = self.windows.remove(i);
        self.redraw(w.area());
        if self.keyboard == Some(id) {
            // Its program may wait for the end of the pipe.
            let _ = close(core::mem::replace(&mut w.events, NO_HANDLE));
            self.fade_out(w);
        }
        self.update_focus();
    }

    /// Put a window on top, and back on the screen if it was minimized.
    pub fn raise(&mut self, id: u64) {
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return };
        let place = self.minimized_place(id);
        let mut w = self.windows.remove(i);
        if w.minimized {
            w.minimized = false;
            w.grow_from(place);
        }
        if self.keyboard != Some(id) {
            self.redraw(w.area());
        }
        self.windows.push(w);
        self.update_focus();
    }

    pub fn minimize(&mut self, id: u64) {
        let Some(w) = self.window(id).filter(|w| !w.minimized) else { return };
        w.minimized = true;
        let area = w.area();
        let place = self.minimized_place(id);
        self.window(id).unwrap().shrink_to(place);
        self.redraw(area);
        self.update_focus();
    }

    /// Fill the work area, or go back to the size from before.
    pub fn zoom(&mut self, id: u64) {
        let area = self.work_area();
        match self.window(id).and_then(|w| w.restore.take()) {
            Some(old) => self.slide(id, old),
            None => self.fill(id, area),
        }
    }
    /// Make a window as large as a part of the screen.
    pub fn fill(&mut self, id: u64, area: Rect) {
        let Some(w) = self.window(id).filter(|w| w.resizable()) else { return };
        let (title, (min_w, min_h)) = (w.title_height(), w.min_size());
        let (width, height) = (area.w.max(min_w).min(gui::MAX_WIDTH as i32), (area.h - title).max(min_h).min(gui::MAX_HEIGHT as i32));
        // At the screen's right side, stay there even if it is too wide.
        let x = if area.x > 0 { area.x + area.w - width } else { area.x };
        w.restore = w.restore.or(Some(w.at));
        self.slide(id, rect(x, area.y + title, width, height));
    }
    fn slide(&mut self, id: u64, at: Rect) {
        let Some(w) = self.window(id) else { return };
        let (area, old) = (w.area(), w.motion.as_ref().map_or(w.outer(), |m| m.now.0));
        w.at = at;
        w.slide(old);
        w.send_size();
        self.redraw(area);
    }
    /// Without animation
    fn place(&mut self, id: u64, at: Rect) {
        let Some(w) = self.window(id).filter(|w| w.at != at) else { return };
        let old = w.area();
        w.motion = None;
        w.at = at;
        w.send_size();
        let new = w.area();
        self.redraw(old);
        self.redraw(new);
    }

    /// `gui::RESIZE`
    pub fn change_pixels(&mut self, m: &Message) -> Result<()> {
        let [id, w, h] = m.args;
        let old = self.window(id).filter(|w| w.pid == m.sender).ok_or(Errno::NotFound)?;
        if !old.resizable() {
            return Err(Errno::Invalid);
        }
        // Even a bad answer is one, so a later size is sent, but never this again.
        old.size_unanswered = false;
        let pixels = self.map_pixels(m.handles[0], w, h, id)?;
        let window = self.window(id).unwrap();
        let _ = unsafe { unmap_memory(core::mem::replace(&mut window.pixels, pixels)) };
        window.size = (w as i32, h as i32);
        window.send_size();
        self.redraw_content(id);
        Ok(())
    }
    /// Show the pixels of a window again.
    pub fn redraw_content(&mut self, id: u64) {
        // While it moves, it is redrawn anyway.
        let Some(at) = self.window(id).filter(|w| !w.minimized && w.motion.is_none()).map(|w| w.at) else { return };
        // The round corners make it necessary to draw what is behind them. Apart
        // from the rest, that is quick.
        let main = (at.h - super::draw::RADIUS).max(0);
        self.redraw(rect(at.x, at.y, at.w, main));
        self.redraw(rect(at.x, at.y + main, at.w, at.h - main));
    }
    /// `gui::POINTER`
    pub fn set_shape(&mut self, id: u64, shape: u64) -> Result<()> {
        if shape > gui::shape::RESIZE_UP {
            return Err(Errno::Invalid);
        }
        self.window(id).ok_or(Errno::NotFound)?.shape = shape;
        Ok(())
    }

    pub fn ask_to_close(&mut self, id: u64) {
        let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
        if !w.send(Event::Close) {
            // It has not looked at its events for a long time.
            println!("desktop: ending {} (pid {}), which does not respond", w.title, w.pid);
            let _ = kill(w.pid);
        }
    }

    pub fn drag(&mut self, grab: Grab, x: i32, y: i32, button: bool) {
        let area = self.work_area();
        match grab {
            Grab::Move(id, dx, dy, _) => {
                let Some(w) = self.window(id) else { return };
                let (mut at, title) = (rect(x - dx, y - dy, w.at.w, w.at.h), w.title_height());
                if let Some(old) = w.restore {
                    if (at.x - w.at.x).abs().max((at.y - w.at.y).abs()) < STICKY {
                        return;
                    }
                    // Keep the pointer over the same part of the title bar.
                    let dx = dx * old.w / w.at.w;
                    w.restore = None;
                    at = rect(x - dx, at.y, old.w, old.h);
                    self.grab = Some(Grab::Move(id, dx, dy, old));
                }
                // Keep a part of the title bar within reach.
                at.x = at.x.clamp(area.x + 60 - at.w, area.x + area.w - 60);
                at.y = at.y.clamp(area.y + title, area.y + area.h);
                if self.window(id).is_some_and(|w| w.at != at) {
                    self.bar_click = (0, 0);
                }
                self.place(id, at);
                let half = area.w / 2;
                let side = match x {
                    0 => Some(rect(area.x, area.y, half, area.h)),
                    x if x == self.screen.w - 1 => Some(rect(area.x + half, area.y, area.w - half, area.h)),
                    _ => None,
                };
                let side = side.filter(|_| self.window(id).is_some_and(|w| w.resizable()));
                self.show_target(side);
            }
            Grab::Resize(id, (ex, ey), old, from) => {
                let Some(w) = self.window(id) else { return };
                let (min_w, min_h) = w.min_size();
                // The title bar must not get out of reach.
                let most = if ey < 0 { old.y + old.h - area.y - w.title_height() } else { gui::MAX_HEIGHT as i32 };
                let width = (old.w + ex * (x - from.0)).min(gui::MAX_WIDTH as i32).max(min_w);
                let height = (old.h + ey * (y - from.1)).min(most).max(min_h);
                let left = if ex < 0 { old.x + old.w - width } else { old.x };
                let top = if ey < 0 { old.y + old.h - height } else { old.y };
                let at = rect(left, top, width, height);
                if at != w.at {
                    w.restore = None;
                }
                self.place(id, at);
            }
            Grab::Inside(id) => {
                let Some(w) = self.windows.iter().find(|w| w.id == id) else { return };
                let (x, y) = ((x - w.at.x) as i16, (y - w.at.y) as i16);
                w.send(if button { Event::Drag { x, y } } else { Event::Up { x, y } });
            }
            Grab::Menu if button => self.menu_motion(x, y),
            Grab::Menu => self.menu_release(x, y),
        }
    }
    /// The button is no longer down.
    pub fn drop_grab(&mut self) {
        if let (Some(Grab::Move(id, .., start)), Some(target)) = (self.grab.take(), self.target) {
            if let Some(w) = self.window(id) {
                w.restore = Some(start);
            }
            self.fill(id, target);
        }
        self.show_target(None);
    }
    /// Show what a window will fill if it is let go now.
    fn show_target(&mut self, target: Option<Rect>) {
        let old = core::mem::replace(&mut self.target, target);
        if old != target {
            old.into_iter().chain(target).for_each(|r| self.redraw(r));
        }
    }

    /// The topmost window at a position, if it is not under the bar, the Dock or
    /// the menu, and which part of it
    fn window_at(&self, x: i32, y: i32) -> Option<(&Window, Part)> {
        if [self.bar(), self.dock(), self.menu_area()].iter().any(|r| r.contains(x, y)) {
            return None;
        }
        self.windows.iter().rev().filter(|w| !w.minimized).find_map(|w| Some((w, w.part(x, y)?)))
    }
    /// What the pointer should look like now, and the window whose buttons it
    /// is over
    pub fn pointer_looks(&self) -> (u64, Option<u64>) {
        let (x, y) = self.pointer;
        let arrow = (gui::shape::ARROW, None);
        match self.grab {
            Some(Grab::Resize(_, edge, ..)) => (edge_shape(edge), None),
            Some(Grab::Move(..) | Grab::Menu) => arrow,
            Some(Grab::Inside(id)) => self.windows.iter().find(|w| w.id == id).map_or(arrow, |w| (w.shape, None)),
            None => match self.window_at(x, y) {
                Some((_, Part::Edge(dx, dy))) => (edge_shape((dx, dy)), None),
                Some((w, Part::Inside)) => (w.shape, None),
                Some((w, Part::Close | Part::Minimize | Part::Zoom)) => (gui::shape::ARROW, Some(w.id)),
                _ => arrow,
            },
        }
    }

    pub fn hover(&mut self, x: i32, y: i32) {
        let over = self.window_at(x, y).filter(|(_, part)| *part == Part::Inside).map(|(w, _)| w.id);
        for w in &mut self.windows {
            w.hover(if Some(w.id) == over { ((x - w.at.x) as i16, (y - w.at.y) as i16) } else { OUTSIDE });
        }
    }

    pub fn window_click(&mut self, x: i32, y: i32) {
        let Some((w, part)) = self.window_at(x, y) else { return };
        let (id, at) = (w.id, w.at);
        self.raise(id);
        match part {
            Part::Close => self.ask_to_close(id),
            Part::Minimize => self.minimize(id),
            Part::Zoom => self.zoom(id),
            Part::Edge(ex, ey) => self.grab = Some(Grab::Resize(id, (ex, ey), at, (x, y))),
            Part::Bar => {
                let now = uptime_ms();
                let (last, when) = core::mem::replace(&mut self.bar_click, (id, now));
                if last == id && now - when < DOUBLE_CLICK_MS {
                    self.bar_click = (0, 0);
                    self.zoom(id);
                } else {
                    self.grab = Some(Grab::Move(id, x - at.x, y - at.y, at));
                }
            }
            Part::Inside => {
                self.grab = Some(Grab::Inside(id));
                let w = self.windows.last_mut().unwrap();
                // A position from before the click must not arrive after it.
                w.hover = w.hover_sent;
                w.send(Event::Down { x: (x - at.x) as i16, y: (y - at.y) as i16 });
            }
        }
    }

    pub fn window_right_click(&mut self, x: i32, y: i32) {
        let Some((w, Part::Inside)) = self.window_at(x, y) else { return };
        let (id, at) = (w.id, w.at);
        self.raise(id);
        self.windows.last().unwrap().send(Event::RightDown { x: (x - at.x) as i16, y: (y - at.y) as i16 });
    }

    pub fn window_wheel(&mut self, by: i16, x: i32, y: i32) {
        if let Some((w, _)) = self.window_at(x, y) {
            w.send(Event::Wheel { by, x: (x - w.at.x) as i16, y: (y - w.at.y) as i16 });
        }
    }
}
