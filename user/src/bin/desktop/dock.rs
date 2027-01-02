//! The Dock at the bottom: programs to start and those that are open. Each
//! process with windows has an icon. That of a pinned program stands for the
//! first process that runs it; further ones get their own, after the pinned.
use super::{
    menu::{Action, Item},
    programs::Program,
    windows::Window,
    Desktop,
};
use alloc::{format, string::String, vec::Vec};
use user::ui::{color, rect, text_width, Canvas, Rect, BODY};
use user::*;

const DOCK_H: i32 = 60;
/// Between the Dock and the edge of the screen, and windows that fill it
const MARGIN: i32 = 6;
/// What the Dock takes from windows
pub const DOCK_ROOM: i32 = DOCK_H + 2 * MARGIN;
/// An icon with the gap to the next one. Less if there are many.
const CELL: i32 = 52;
const PAD: i32 = 8;
/// Before the last icon
const LINE_ROOM: i32 = 12;
const TIP_H: i32 = 24;
const MAX_PINS: usize = 16;

/// The icon for the list of everything, which is not a program itself
const APPLICATIONS: &str = "Applications";
/// One program in each line, as in `Program::id`
const PINS: &str = "/disk/data/desktop/dock";
/// Pinned at first
const DEFAULT_PINS: usize = 5;

#[derive(Clone, PartialEq)]
pub struct Tile {
    pub at: Rect,
    pub program: Program,
    /// The process, if it is open
    pub pid: Option<u64>,
    /// What it shows when the pointer is over it
    label: String,
}
impl Tile {
    fn lists_all(&self) -> bool {
        self.pid.is_none() && self.program.id.is_empty()
    }
}

pub fn read_pins() -> Vec<Program> {
    match read_text(PINS) {
        Ok(text) => text.lines().filter_map(Program::find).take(MAX_PINS).collect(),
        Err(_) => Program::all_of_system().take(DEFAULT_PINS).collect(),
    }
}
fn write_pins(pins: &[Program]) -> Result<()> {
    for dir in ["/disk/data", "/disk/data/desktop"] {
        match mkdir(dir) {
            Ok(()) | Err(Errno::Exists) => {}
            Err(e) => return Err(e),
        }
    }
    let new = format!("{PINS}.new");
    let text: String = pins.iter().map(|p| format!("{}\n", p.id)).collect();
    write_file(&new, text.as_bytes())?;
    rename(&new, PINS)
}

/// The picture of an installed program, in the size that its tiles have
pub struct Icon {
    id: String,
    size: i32,
    /// Empty if it has none that can be shown
    pixels: Vec<u32>,
}
impl Icon {
    /// From icon.png next to the program's file. Anybody can have made it.
    fn load(program: &Program, size: i32) -> Self {
        const MAX_FILE: usize = 512 << 10;
        const LIMITS: picture::Limits = picture::Limits { side: 512, memory: 4 << 20 };
        let read = || {
            let file = program.file()?;
            let path = format!("{}/icon.png", file.rsplit_once('/')?.0);
            let picture = picture::decode(&read_file(&path, MAX_FILE).ok()?, &LIMITS).ok()?;
            Some(picture.scaled(size, size).pixels)
        };
        Self { id: program.id.clone(), size, pixels: read().unwrap_or_default() }
    }
}

impl Desktop {
    /// Around the icons
    pub fn dock(&self) -> Rect {
        let (Some(first), Some(last)) = (self.tiles.first(), self.tiles.last()) else { return Rect::default() };
        let x = first.at.x - PAD;
        rect(x, self.screen.h - MARGIN - DOCK_H, last.at.x + last.at.w + PAD - x, DOCK_H)
    }
    fn arrange_tiles(&self) -> Vec<Tile> {
        // The first window of each process, in the order of their opening
        let mut open: Vec<&Window> = Vec::new();
        let mut windows: Vec<&Window> = self.windows.iter().collect();
        windows.sort_by_key(|w| w.id);
        for w in windows {
            if open.iter().all(|o| o.pid != w.pid) {
                open.push(w);
            }
        }
        let mut all: Vec<(Program, Option<u64>)> = Vec::new();
        for pin in &self.pins {
            let first = open.iter().position(|w| w.program.id == pin.id);
            all.push((pin.clone(), first.map(|i| open.remove(i).pid)));
        }
        all.extend(open.iter().map(|w| (w.program.clone(), Some(w.pid))));
        all.push((Program { id: String::new(), name: APPLICATIONS.into() }, None));

        let n = all.len() as i32;
        let cell = ((self.screen.w - 2 * (MARGIN + PAD) - LINE_ROOM) / n).min(CELL);
        let size = cell - (cell / 6).max(1);
        let left = (self.screen.w - n * cell - LINE_ROOM + cell - size) / 2;
        let y = self.screen.h - MARGIN - DOCK_H + 6 + (44 - size) / 2;
        let place = |(i, (program, pid)): (i32, (Program, Option<u64>))| {
            let top = self.windows.iter().rev().find(|w| Some(w.pid) == pid);
            let label = top.map_or(&program.name, |w| &w.title).clone();
            let line = if i == n - 1 { LINE_ROOM } else { 0 };
            Tile { at: rect(left + i * cell + line, y, size, size), program, pid, label }
        };
        (0..).zip(all).map(place).collect()
    }
    /// Only what has just come into the Dock is read.
    fn load_icons(&mut self, tiles: &[Tile]) {
        let shows = |i: &Icon, t: &Tile| i.id == t.program.id && i.size == t.at.w;
        self.icons.retain(|i| tiles.iter().any(|t| shows(i, t)));
        for t in tiles.iter().filter(|t| t.program.is_installed()) {
            if !self.icons.iter().any(|i| shows(i, t)) {
                self.icons.push(Icon::load(&t.program, t.at.w));
            }
        }
    }
    fn draw_icon(&self, c: &mut Canvas, tile: &Tile) {
        let own = self.icons.iter().find(|i| i.id == tile.program.id && !i.pixels.is_empty());
        match own {
            Some(icon) => c.picture(tile.at, &icon.pixels),
            None if tile.lists_all() => c.icon(tile.at, "applications"),
            // Any other name has the icon that stands for all programs.
            None => c.icon(tile.at, tile.program.id.strip_prefix("/bin/").unwrap_or("")),
        }
    }
    fn tile_at(&self, x: i32, y: i32) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.at.contains(x, y))
    }
    /// Show what has changed.
    pub fn update_dock(&mut self) {
        let tiles = self.arrange_tiles();
        if tiles != self.tiles {
            self.redraw(self.dock());
            self.load_icons(&tiles);
            self.tiles = tiles;
            self.redraw(self.dock());
        }
        let (x, y) = self.pointer;
        let over = self.tile_at(x, y).filter(|_| self.menu.is_none() && self.grab.is_none());
        let tip = over.map(|t| {
            let w = (text_width(&t.label) + 20).min(self.screen.w);
            let left = (t.at.x + (t.at.w - w) / 2).clamp(0, self.screen.w - w);
            (rect(left, self.dock().y - TIP_H - 6, w, TIP_H), t.label.clone())
        });
        if tip != self.tip {
            let old = core::mem::replace(&mut self.tip, tip);
            let areas = [old.map(|t| t.0), self.tip.as_ref().map(|t| t.0)];
            areas.into_iter().flatten().for_each(|r| self.redraw(r));
        }
    }

    /// Where a minimized window goes to, and comes back from
    pub fn minimized_place(&self, id: u64) -> Rect {
        let pid = self.windows.iter().find(|w| w.id == id).map(|w| w.pid);
        self.tiles.iter().find(|t| t.pid == pid).map_or(self.dock(), |t| t.at)
    }
    /// The window that a click on the process's icon brings back: the last one
    /// that was minimized, if no other can be seen.
    pub fn window_to_restore(&self, pid: u64) -> Option<&Window> {
        let mut own = self.windows.iter().rev().filter(|w| w.pid == pid);
        own.clone().all(|w| w.minimized).then(|| own.next())?
    }

    pub fn start(&mut self, program: &Program) {
        let now = uptime_ms();
        // Not twice for a double click
        if self.starting.as_ref().is_some_and(|(id, when)| *id == program.id && now - when < 1000) {
            return;
        }
        match program.file().ok_or(Errno::NotFound).and_then(|file| spawn(&file, "")) {
            Ok(pid) => {
                self.starting = Some((program.id.clone(), now));
                // Only needed until it opens a window
                self.started.truncate(31);
                self.started.insert(0, (pid, program.clone()));
            }
            Err(e) => println!("desktop: cannot start {}: {e:?}", program.name),
        }
    }
    pub fn pin(&mut self, program: &Program, on: bool) {
        self.pins.retain(|p| p.id != program.id);
        if on {
            self.pins.truncate(MAX_PINS - 1);
            self.pins.push(program.clone());
        }
        if let Err(e) = write_pins(&self.pins) {
            println!("desktop: the Dock will be forgotten: {e:?}");
        }
    }

    pub fn dock_click(&mut self, x: i32, y: i32) {
        let Some(tile) = self.tile_at(x, y).cloned() else { return };
        let Some(pid) = tile.pid else {
            return if tile.lists_all() { self.list_programs(true) } else { self.start(&tile.program) };
        };
        // All of its windows come to the front, in the order they have.
        let restored = self.window_to_restore(pid).map(|w| w.id);
        let seen = self.windows.iter().filter(|w| w.pid == pid && !w.minimized).map(|w| w.id);
        for id in seen.chain(restored).collect::<Vec<_>>() {
            self.raise(id);
        }
    }
    pub fn dock_right_click(&mut self, x: i32, y: i32) {
        let Some(tile) = self.tile_at(x, y).cloned() else { return };
        if tile.lists_all() {
            return self.list_programs(false);
        }
        let program = tile.program;
        let mut items = Vec::new();
        if let Some(pid) = tile.pid {
            let own = self.windows.iter().filter(|w| w.pid == pid);
            items.extend(own.map(|w| Item::new(if w.title.is_empty() { &program.name } else { &w.title }, Action::Raise(w.id))));
            items.push(Item::line());
        }
        if !program.id.is_empty() {
            let pinned = self.pins.contains(&program);
            items.push(Item::new(if tile.pid.is_some() { "New window" } else { "Open" }, Action::Start(program.clone())));
            items.push(Item::new(if pinned { "Remove from Dock" } else { "Keep in Dock" }, Action::Pin(program, !pinned)));
        }
        if let Some(pid) = tile.pid {
            items.push(Item::new("Quit", Action::Quit(pid)));
        }
        self.open_menu(None, tile.at, items);
    }
    /// The menu with everything that can be started. `grab`: the button that
    /// opened it is still down, and can choose when it is let go.
    pub fn list_programs(&mut self, grab: bool) {
        let item = |p: Program| Item::new(&p.name.clone(), Action::Start(p));
        let mut items: Vec<Item> = Program::all_of_system().map(item).collect();
        let installed = Program::all_installed();
        if !installed.is_empty() {
            items.push(Item::line());
        }
        items.extend(installed.into_iter().map(item));
        let from = self.tiles.last().map_or(Rect::default(), |t| t.at);
        self.open_menu(None, from, items);
        if grab {
            self.grab = Some(super::windows::Grab::Menu);
        }
    }

    pub fn draw_dock(&self, c: &mut Canvas) {
        let dock = self.dock();
        if let Some((at, label)) = &self.tip {
            c.round(*at, 6, color::NIGHT, 225, None);
            c.label(rect(at.x + 10, at.y, at.w - 20, at.h), label, &BODY, color::PAPER);
        }
        if dock.intersect(c.clip).is_empty() {
            return;
        }
        c.rounded(dock, 16, |c| unsafe { c.stretch(dock, &color::PAPER, 1, 1, 150) });
        c.round(dock, 16, 0xFFFFFF, 90, Some(1));
        for t in &self.tiles {
            if t.lists_all() {
                c.round(rect(t.at.x - 10, dock.y + 12, 1, DOCK_H - 24), 0, color::INK, 70, None);
            }
            self.draw_icon(c, t);
            if t.pid.is_some() {
                c.round(rect(t.at.x + t.at.w / 2 - 2, dock.y + DOCK_H - 8, 4, 4), 2, color::INK, 255, None);
            }
        }
    }
}
