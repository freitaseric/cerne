//! Menus: the bar at the top with those of the active program, and the one
//! that is open, which may also belong to the Dock.
use super::{
    dock::DOCK_ROOM,
    programs::Program,
    windows::{Grab, Window},
    Desktop,
};
use alloc::{format, string::String, vec, vec::Vec};
use user::ui::{color, key, rect, text_width, Canvas, Event, Rect, Style, BODY, STRONG};
use user::*;

pub const BAR_H: i32 = 26;
const SYSTEM: &str = "Cerne";
const SHUT_DOWN: &str = "Shut down";
const RESTART: &str = "Restart";
const CONFIRM: &str = "Really?";
/// If programs have been asked already and there are still windows
const INSIST: &str = "Without saving?";
/// How long programs may ask about unsaved work. After that, the user has
/// changed their mind, and closing the last window does not end anything.
const ENDING_MS: u64 = 30_000;

const ROW: i32 = 24;
const LINE_ROW: i32 = 9;
/// Above and below the items. More if they can be scrolled: room for the arrows.
const PAD: i32 = 5;
const ARROWS: i32 = 18;
const MIN_W: i32 = 180;
const MAX_W: i32 = 420;
const RADIUS: i32 = 8;

#[derive(Clone, PartialEq)]
pub enum Action {
    /// Tell a program: its window, and the number of the item
    Tell(u64, u16),
    Raise(u64),
    Close(u64),
    Minimize(u64),
    Zoom(u64),
    /// All windows of a process
    Quit(u64),
    Start(Program),
    Pin(Program, bool),
    ListPrograms,
    About,
    /// Ask whether to do that.
    End(Power),
    ReallyEnd(Power),
}

#[derive(Clone, PartialEq)]
pub struct Item {
    /// Empty for a line between items
    label: String,
    shortcut: String,
    /// None if it cannot be chosen
    action: Option<Action>,
}
impl Item {
    pub fn new(label: &str, action: Action) -> Self {
        Self { label: label.into(), shortcut: String::new(), action: Some(action) }
    }
    pub fn line() -> Self {
        Self { label: String::new(), shortcut: String::new(), action: None }
    }
    fn note(label: String) -> Self {
        Self { label, ..Self::line() }
    }
    fn height(&self) -> i32 {
        if self.label.is_empty() { LINE_ROW } else { ROW }
    }
}

/// The menu that is open
pub struct Menu {
    /// Its place among the bar's titles, if it is from there
    bar: Option<usize>,
    /// What was clicked to open it
    from: Rect,
    area: Rect,
    items: Vec<Item>,
    /// The first item to be seen. All of them fit unless `scrolls`.
    top: usize,
    scrolls: bool,
    chosen: Option<usize>,
}
impl Menu {
    /// The part with the items
    fn inner(&self) -> Rect {
        let pad = if self.scrolls { ARROWS } else { PAD };
        rect(self.area.x + 5, self.area.y + pad, self.area.w - 10, self.area.h - 2 * pad)
    }
    /// The items that can be seen, and where
    fn rows(&self) -> impl Iterator<Item = (usize, Rect, &Item)> {
        let (inner, mut y) = (self.inner(), self.inner().y);
        let rows = self.items.iter().enumerate().skip(self.top).map(move |(i, item)| {
            y += item.height();
            (i, rect(inner.x, y - item.height(), inner.w, item.height()), item)
        });
        rows.take_while(move |(_, r, _)| r.y + r.h <= inner.y + inner.h)
    }
    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        self.rows().find(|(_, r, item)| r.contains(x, y) && item.action.is_some()).map(|r| r.0)
    }
    /// What `top` is when the last item can be seen
    fn last_top(&self) -> usize {
        let mut room = self.inner().h;
        let fit = self.items.iter().rev().take_while(|i| {
            room -= i.height();
            room >= 0
        });
        self.items.len() - fit.count()
    }
    fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by).min(self.last_top());
    }
    /// Go to the next item that can be chosen, or with `by` -1 to the one before.
    fn step(&mut self, by: isize) {
        let n = self.items.len() as isize;
        let from = self.chosen.map_or(if by > 0 { -1 } else { n }, |i| i as isize);
        let places = (1..=n).map(|i| (from + i * by).rem_euclid(n) as usize);
        let Some(i) = places.into_iter().find(|&i| self.items[i].action.is_some()) else { return };
        self.chosen = Some(i);
        self.top = self.top.min(i);
        while self.rows().all(|r| r.0 != i) && self.top < i {
            self.top += 1;
        }
    }
}

/// Read what `gui::MENU` describes: titles with their items, for a window.
pub fn parse(text: &str, window: u64) -> Result<Vec<(String, Vec<Item>)>> {
    if text.chars().any(|c| c.is_control() && c != '\t' && c != '\n') {
        return Err(Errno::Invalid);
    }
    let mut menus: Vec<(String, Vec<Item>)> = Vec::new();
    for line in text.lines() {
        let Some(line) = line.strip_prefix('\t') else {
            if line.is_empty() || line.contains('\t') {
                return Err(Errno::Invalid);
            }
            menus.push((line.into(), Vec::new()));
            continue;
        };
        let (_, items) = menus.last_mut().ok_or(Errno::Invalid)?;
        if line == "-" {
            items.push(Item::line());
            continue;
        }
        let mut parts = line.split('\t');
        let id: u16 = parts.next().and_then(|n| n.parse().ok()).ok_or(Errno::Invalid)?;
        let label = parts.next().filter(|l| !l.is_empty()).ok_or(Errno::Invalid)?;
        let shortcut = parts.next().unwrap_or("").into();
        if parts.next().is_some() {
            return Err(Errno::Invalid);
        }
        items.push(Item { label: label.into(), shortcut, action: (id != 0).then_some(Action::Tell(window, id)) });
    }
    Ok(menus)
}

fn about(screen: Rect) -> Vec<Item> {
    let memory = read_text("/sys/memory").unwrap_or_default();
    let mib = |key| memory.lines().find_map(|l| l.strip_prefix(key)?.split(' ').next()?.parse::<u64>().ok()).unwrap_or(0) / 1024;
    vec![
        Item::note(format!("Cerne {}", env!("CARGO_PKG_VERSION"))),
        Item::line(),
        Item::note(format!("Memory: {} of {} MiB free", mib("free "), mib("total "))),
        Item::note(format!("Screen: {} x {}", screen.w, screen.h)),
    ]
}

/// The second one is the name of the program.
fn title_style(i: usize) -> Style {
    if i == 1 { STRONG } else { BODY }
}

impl Desktop {
    pub fn bar(&self) -> Rect {
        rect(0, 0, self.screen.w, BAR_H)
    }
    fn clock_x(&self) -> i32 {
        self.screen.w - 14 - text_width(&self.clock)
    }
    /// Keep the clock right.
    pub fn tick(&mut self) {
        let now = read_text("/dev/clock").unwrap_or_default();
        // "2027-01-01 13:05:09": show hours and minutes
        let now = now.get(11..16).unwrap_or("");
        if now != self.clock {
            self.clock = now.into();
            self.redraw(self.bar());
        }
    }

    /// The menus in the bar: the system's, one that every program has, and
    /// those that the active window's program sent
    fn bar_menus(&self) -> Vec<(String, Vec<Item>)> {
        let system = vec![
            Item::new("About this computer", Action::About),
            Item::new("Applications", Action::ListPrograms),
            Item::line(),
            Item::new(RESTART, Action::End(Power::Restart)),
            Item::new(SHUT_DOWN, Action::End(Power::Off)),
        ];
        let mut all = vec![(SYSTEM.into(), system)];
        if let Some(w) = self.focused() {
            let close = Item { shortcut: "Alt+F4".into(), ..Item::new("Close window", Action::Close(w.id)) };
            let zoom = Item { action: w.resizable().then_some(Action::Zoom(w.id)), ..Item::note("Zoom".into()) };
            let minimize = Item::new("Minimize", Action::Minimize(w.id));
            all.push((w.program.name.clone(), vec![close, minimize, zoom, Item::line(), Item::new("Quit", Action::Quit(w.pid))]));
            all.extend(parse(&w.menus, w.id).unwrap_or_default());
        }
        all
    }
    /// Show what has changed in the bar, and in the menu that is open there.
    pub fn update_bar(&mut self) {
        let (mut menus, mut x, end) = (self.bar_menus(), 6, self.clock_x() - 16);
        let places = menus.iter().enumerate().map(|(i, (title, _))| {
            let at = rect(x, 2, title_style(i).width(title) + 20, BAR_H - 4);
            x += at.w;
            (at, title.clone())
        });
        // Those for which there is no room are left out.
        let titles: Vec<_> = places.take_while(|(r, _)| r.x + r.w <= end).collect();
        if titles != self.titles {
            self.titles = titles;
            self.redraw(self.bar());
        }
        let other_window = core::mem::replace(&mut self.bar_of, self.keyboard) != self.keyboard;
        // The first one is always the same, and may be showing something else.
        let Some((i, menu)) = self.menu.as_ref().and_then(|m| Some((m.bar.filter(|&i| i > 0)?, m))) else { return };
        if other_window || i >= self.titles.len() {
            self.close_menu();
        } else if menus[i].1 != menu.items {
            self.change_items(menus.swap_remove(i).1);
        }
    }

    pub fn menu_area(&self) -> Rect {
        self.menu.as_ref().map_or(Rect::default(), |m| m.area)
    }
    /// Menus from the bar are below it, others above the Dock.
    pub fn open_menu(&mut self, bar: Option<usize>, from: Rect, items: Vec<Item>) {
        self.close_menu();
        let wide = |i: &Item| text_width(&i.label) + text_width(&i.shortcut) + if i.shortcut.is_empty() { 34 } else { 58 };
        let w = items.iter().map(wide).max().unwrap_or(0).clamp(MIN_W, MAX_W).min(self.screen.w);
        let room = self.screen.h - BAR_H - DOCK_ROOM - 8;
        let all = items.iter().map(Item::height).sum::<i32>() + 2 * PAD;
        let (x, y, h) = match bar {
            Some(_) => (from.x, BAR_H + 2, all.min(room)),
            None => (from.x + (from.w - w) / 2, self.screen.h - DOCK_ROOM - all.min(room), all.min(room)),
        };
        let area = rect(x.clamp(0, self.screen.w - w), y, w, h);
        self.menu = Some(Menu { bar, from, area, items, top: 0, scrolls: all > room, chosen: None });
        self.redraw(area.shadow());
        self.redraw(from);
    }
    fn open_bar_menu(&mut self, i: usize) {
        // The window may have gone since the bar was drawn.
        let items = self.bar_menus().into_iter().nth(i).map(|m| m.1);
        if let (Some(items), Some((from, _))) = (items, self.titles.get(i)) {
            self.open_menu(Some(i), *from, items);
        }
    }
    /// True if one was open.
    pub fn close_menu(&mut self) -> bool {
        let Some(menu) = self.menu.take() else { return false };
        self.redraw(menu.area.shadow());
        self.redraw(menu.from);
        true
    }
    /// Show something else in the same place.
    fn change_items(&mut self, items: Vec<Item>) {
        let Some(old) = self.menu.take() else { return };
        self.redraw(old.area.shadow());
        self.open_menu(old.bar, old.from, items);
        let menu = self.menu.as_mut().unwrap();
        menu.chosen = old.chosen.filter(|&i| menu.items.get(i).is_some_and(|i| i.action.is_some()));
        menu.scroll(old.top as isize);
    }
    /// Change something in the menu, and draw it again if that was visible.
    fn with_menu(&mut self, change: impl FnOnce(&mut Menu)) {
        let Some(menu) = &mut self.menu else { return };
        let before = (menu.top, menu.chosen);
        change(menu);
        if (menu.top, menu.chosen) != before {
            self.redraw(self.menu_area());
        }
    }

    // --- Mouse and keyboard. Items are chosen when the button is let go, so
    // that it can be held from the title to the item.

    /// The button was pressed. A click outside closes the menu, and does what
    /// it does, unless that was to open the same menu. True if nothing is left
    /// to do.
    pub fn menu_press(&mut self, x: i32, y: i32) -> bool {
        let Some(menu) = &self.menu else { return false };
        if menu.area.contains(x, y) {
            self.grab = Some(Grab::Menu);
            self.menu_motion(x, y);
            return true;
        }
        let again = menu.from.contains(x, y);
        self.close_menu();
        again
    }
    fn title_at(&self, x: i32, y: i32) -> Option<usize> {
        self.titles.iter().position(|(r, _)| r.contains(x, y))
    }
    pub fn bar_press(&mut self, x: i32, y: i32) {
        if let Some(i) = self.title_at(x, y) {
            self.open_bar_menu(i);
            self.grab = Some(Grab::Menu);
        }
    }
    pub fn menu_motion(&mut self, x: i32, y: i32) {
        let Some(bar) = self.menu.as_ref().map(|m| m.bar) else { return };
        match self.title_at(x, y) {
            Some(i) if bar.is_some_and(|b| b != i) => self.open_bar_menu(i),
            _ => self.with_menu(|m| m.chosen = m.item_at(x, y)),
        }
    }
    pub fn menu_release(&mut self, x: i32, y: i32) {
        let Some(menu) = &self.menu else { return };
        if let Some(i) = menu.item_at(x, y) {
            self.choose(i);
        } else if !menu.area.contains(x, y) {
            if !menu.from.contains(x, y) {
                self.close_menu();
            }
        } else if menu.scrolls && !menu.inner().contains(x, y) {
            // The arrows go a page further.
            let page = menu.rows().count().max(2) as isize - 1;
            let by = if y < menu.inner().y { -page } else { page };
            self.with_menu(|m| m.scroll(by));
        }
    }
    pub fn menu_wheel(&mut self, by: i16) {
        let (x, y) = self.pointer;
        self.with_menu(|m| {
            m.scroll(by as isize * 2);
            m.chosen = m.item_at(x, y);
        });
    }
    /// For those without a mouse
    pub fn open_first_menu(&mut self) {
        if !self.titles.is_empty() {
            self.open_bar_menu(0);
            self.with_menu(|m| m.step(1));
        }
    }
    pub fn menu_key(&mut self, code: u16, ch: Option<char>) {
        let Some(menu) = &self.menu else { return };
        match code {
            _ if ch == Some('\n') => {
                if let Some(i) = menu.chosen {
                    self.choose(i);
                }
            }
            key::ESC => drop(self.close_menu()),
            key::UP => self.with_menu(|m| m.step(-1)),
            key::DOWN => self.with_menu(|m| m.step(1)),
            key::LEFT | key::RIGHT => {
                let Some(i) = menu.bar else { return };
                let n = self.titles.len();
                self.open_bar_menu((i + if code == key::LEFT { n - 1 } else { 1 }) % n);
                self.with_menu(|m| m.step(1));
            }
            _ => {}
        }
    }

    fn choose(&mut self, i: usize) {
        let Some(action) = self.menu.as_ref().and_then(|m| m.items[i].action.clone()) else { return };
        match action {
            Action::About => return self.change_items(about(self.screen)),
            Action::End(how) => {
                let mut items = self.menu.as_ref().unwrap().items.clone();
                items[i] = Item::new(if self.is_ending() { INSIST } else { CONFIRM }, Action::ReallyEnd(how));
                return self.change_items(items);
            }
            _ => {}
        }
        self.close_menu();
        match action {
            Action::Tell(window, item) => {
                if let Some(w) = self.windows.iter().find(|w| w.id == window) {
                    w.send(Event::Menu(item));
                }
            }
            Action::Raise(id) => self.raise(id),
            Action::Close(id) => self.ask_to_close(id),
            Action::Minimize(id) => self.minimize(id),
            Action::Zoom(id) => self.zoom(id),
            Action::Quit(pid) => {
                let own: Vec<u64> = self.windows.iter().filter(|w| w.pid == pid).map(|w| w.id).collect();
                own.into_iter().for_each(|id| self.ask_to_close(id));
            }
            Action::Start(program) => self.start(&program),
            Action::Pin(program, on) => self.pin(&program, on),
            Action::ListPrograms => {
                self.list_programs(false);
                self.with_menu(|m| m.step(1));
            }
            Action::ReallyEnd(how) => self.end(how),
            Action::About | Action::End(_) => {}
        }
    }
    pub fn is_ending(&self) -> bool {
        self.ending.is_some_and(|(_, until)| uptime_ms() < until)
    }
    /// Close all windows. The main loop ends once none is left: programs may ask
    /// about unsaved work, and keep theirs. The second time, do not wait for them.
    fn end(&mut self, how: Power) {
        self.done = self.is_ending();
        self.ending = Some((how, uptime_ms() + ENDING_MS));
        let all: Vec<(u64, bool)> = self.windows.iter().map(|w| (w.id, w.minimized)).collect();
        for (id, minimized) in all {
            if minimized {
                self.raise(id); // its question has to be seen
            }
            self.ask_to_close(id);
        }
    }

    // --- What it looks like

    pub fn draw_bar(&self, c: &mut Canvas) {
        let bar = self.bar();
        if bar.intersect(c.clip).is_empty() {
            return;
        }
        unsafe { c.stretch(bar, &color::PAPER, 1, 1, 225) };
        c.fill(rect(0, BAR_H - 1, bar.w, 1), 0x8FA39C);
        for (i, (at, title)) in self.titles.iter().enumerate() {
            let open = self.menu.as_ref().is_some_and(|m| m.bar == Some(i));
            if open {
                c.round(*at, 5, color::ACCENT, 255, None);
            }
            let ink = if open { color::PAPER } else { color::INK };
            c.centered(*at, title, &title_style(i), ink);
        }
        // Left of the clock is room for the state of the system.
        let x = self.clock_x();
        c.label(rect(x, 0, bar.w - x, BAR_H), &self.clock, &BODY, color::INK);
    }

    pub fn draw_menu(&self, c: &mut Canvas) {
        let Some(menu) = &self.menu else { return };
        let area = menu.area;
        if area.shadow().intersect(c.clip).is_empty() {
            return;
        }
        c.shadow(area, RADIUS, 110);
        c.round(area, RADIUS, color::PAPER, 255, None);
        c.round(area, RADIUS, color::LINE, 255, Some(1));
        for (i, r, item) in menu.rows() {
            if item.label.is_empty() {
                c.fill(rect(r.x + 8, r.y + r.h / 2, r.w - 16, 1), color::PANEL);
                continue;
            }
            let chosen = menu.chosen == Some(i);
            let danger = matches!(item.action, Some(Action::ReallyEnd(_)));
            if chosen {
                c.round(r, 5, if danger { color::DANGER } else { color::ACCENT }, 255, None);
            }
            let ink = match item.action {
                None => color::FAINT,
                _ if chosen => color::PAPER,
                _ if danger => color::DANGER,
                _ => color::INK,
            };
            let (left, wide) = (r.x + 12, text_width(&item.shortcut));
            let right = r.x + r.w - 12 - wide;
            c.label(rect(left, r.y, right - left, r.h), &item.label, &BODY, ink);
            c.label(rect(right, r.y, wide, r.h), &item.shortcut, &BODY, if chosen { ink } else { color::FAINT });
        }
        if menu.scrolls {
            let x = area.x + area.w / 2;
            for i in 0..6 {
                if menu.top > 0 {
                    c.fill(rect(x - i - 1, area.y + 6 + i, 2 * i + 2, 1), color::INK);
                }
                if menu.top < menu.last_top() {
                    c.fill(rect(x - i - 1, area.y + area.h - 7 - i, 2 * i + 2, 1), color::INK);
                }
            }
        }
    }

    /// For tests: what can be clicked, and what it says
    pub fn describe_menus(&self, mut add: impl FnMut(&str, Rect, &str)) {
        for (_, r, item) in self.menu.iter().flat_map(Menu::rows).filter(|r| !r.2.label.is_empty()) {
            add(if item.action.is_some() { "button" } else { "disabled" }, r, &item.label);
        }
        if let Some((_, r, item)) = self.menu.iter().flat_map(Menu::rows).find(|r| self.menu.as_ref().unwrap().chosen == Some(r.0)) {
            add("chosen", r, &item.label);
        }
        self.titles.iter().for_each(|(r, title)| add("button", *r, &format!("menu {title}")));
    }
}

impl Window {
    /// `gui::MENU`
    pub fn set_menus(&mut self, data: &[u8]) -> Result<()> {
        if data.len() > gui::MAX_MENUS {
            return Err(Errno::TooBig);
        }
        let text = core::str::from_utf8(data).map_err(|_| Errno::Invalid)?;
        parse(text, self.id)?;
        // Kept as text, which takes the least memory
        self.menus = text.into();
        Ok(())
    }
}
