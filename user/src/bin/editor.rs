//! A plain text editor. Argument: the file to open.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format, string::{String, ToString}, vec, vec::Vec};
use user::ui::{color, key, rect, text_width, Event, Window, CH, CTRL, CW};
use user::*;

entry!(main);

const COLUMNS: usize = 76;
const ROWS: usize = 30;
const MARGIN: i32 = 8;
const TOP: i32 = 6;
const TEXT_H: i32 = ROWS as i32 * CH + 2 * TOP;
const STATUS_H: i32 = 24;
/// The items do what these letters do with Ctrl, in this order from 1.
const MENUS: &str = "File\n\t1\tNew\tCtrl+N\n\t2\tOpen...\tCtrl+O\n\t-\n\t3\tSave\tCtrl+S\n";
const MENU_KEYS: [char; 3] = ['n', 'o', 's'];
const LIMIT: usize = 1 << 20;
const HELP: &str = "Ctrl+S save   Ctrl+O open   Ctrl+N new";

#[derive(PartialEq)]
enum Asking {
    SaveAs,
    Open,
}

struct Editor {
    path: String,
    lines: Vec<Vec<char>>,
    row: usize,
    column: usize,
    /// First line and column on screen
    top: usize,
    left: usize,
    changed: bool,
    /// A question in the status line, and the answer so far
    asking: Option<(Asking, String)>,
    status: String,
    /// The user was warned that changes would be lost.
    warned: bool,
}

impl Editor {
    fn empty() -> Self {
        Self {
            path: String::new(),
            lines: vec![Vec::new()],
            row: 0,
            column: 0,
            top: 0,
            left: 0,
            changed: false,
            asking: None,
            status: HELP.into(),
            warned: false,
        }
    }
    fn open(&mut self, path: &str) {
        match read_file(path, LIMIT) {
            Ok(data) => match String::from_utf8(data) {
                Ok(text) if !text.contains('\0') => {
                    *self = Self::empty();
                    self.lines = text.split('\n').map(|l| l.trim_end_matches('\r').chars().collect()).collect();
                    self.status = format!("{} lines", self.lines.len());
                }
                // Saving it would damage the file, so do not show it at all.
                _ => return self.status = format!("{path} is not a text file"),
            },
            Err(Errno::NotFound) => {
                *self = Self::empty();
                self.status = "New file".into();
            }
            Err(e) => return self.status = format!("Cannot open {path}: {e:?}"),
        }
        self.path = path.into();
    }
    fn save(&mut self) {
        if self.path.is_empty() {
            self.asking = Some((Asking::SaveAs, "/disk/".into()));
            return;
        }
        let lines: Vec<String> = self.lines.iter().map(|l| l.iter().collect()).collect();
        let text = lines.join("\n");
        // Write a copy first. If the disk is full or the power fails, either
        // the old file or the copy is complete.
        let copy = format!("{}~", self.path);
        let result = write_file(&copy, text.as_bytes())
            .and_then(|_| write_file(&self.path, text.as_bytes()))
            .and_then(|_| unlink(&copy));
        match result {
            Ok(()) => {
                self.changed = false;
                self.warned = false;
                self.status = format!("Saved {} bytes to {}", text.len(), self.path);
            }
            Err(e) => self.status = format!("NOT SAVED: {e:?}"),
        }
    }
    /// True if it is all right to drop the text. Asks once by a warning.
    fn may_discard(&mut self) -> bool {
        if !self.changed || self.warned {
            return true;
        }
        self.warned = true;
        self.status = "Unsaved changes! Ctrl+S saves them; repeat to discard".into();
        false
    }

    fn insert(&mut self, c: char) {
        self.touch();
        if c == '\n' {
            let rest = self.lines[self.row].split_off(self.column);
            self.lines.insert(self.row + 1, rest);
            self.row += 1;
            self.column = 0;
        } else {
            self.lines[self.row].insert(self.column, c);
            self.column += 1;
        }
    }
    fn touch(&mut self) {
        self.changed = true;
        self.warned = false;
    }
    fn back(&mut self) -> bool {
        if self.column > 0 {
            self.column -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.column = self.lines[self.row].len();
        } else {
            return false;
        }
        true
    }
    fn delete(&mut self) {
        if self.column < self.lines[self.row].len() {
            self.lines[self.row].remove(self.column);
        } else if self.row + 1 < self.lines.len() {
            let mut next = self.lines.remove(self.row + 1);
            self.lines[self.row].append(&mut next);
        } else {
            return;
        }
        self.touch();
    }
    fn go_to(&mut self, row: isize, column: usize) {
        self.row = row.clamp(0, self.lines.len() as isize - 1) as usize;
        self.column = column.min(self.lines[self.row].len());
    }
    fn scroll_to_cursor(&mut self) {
        self.top = self.top.clamp((self.row + 1).saturating_sub(ROWS), self.row);
        self.left = self.left.clamp((self.column + 1).saturating_sub(COLUMNS), self.column);
    }

    fn key(&mut self, code: u16, ch: Option<char>, mods: u16) {
        if let Some((kind, mut answer)) = self.asking.take() {
            match (code, ch) {
                (key::ESC, _) => return,
                (_, Some('\n')) if answer.starts_with('/') && !answer.ends_with('/') => {
                    if kind == Asking::Open {
                        self.open(&answer);
                    } else {
                        self.path = answer;
                        self.save();
                    }
                    return;
                }
                (key::BACKSPACE, _) => drop(answer.pop()),
                (_, Some(c)) if c >= ' ' && mods & CTRL == 0 => answer.push(c),
                _ => {}
            }
            self.asking = Some((kind, answer));
            return;
        }
        let (row, column) = (self.row as isize, self.column);
        match (code, ch) {
            (_, Some('s')) if mods & CTRL != 0 => self.save(),
            (_, Some('o')) if mods & CTRL != 0 => {
                if self.may_discard() {
                    self.asking = Some((Asking::Open, "/disk/".into()));
                }
            }
            (_, Some('n')) if mods & CTRL != 0 => {
                if self.may_discard() {
                    *self = Self::empty();
                }
            }
            (key::LEFT, _) => drop(self.back()),
            (key::RIGHT, _) if column < self.lines[self.row].len() => self.column += 1,
            (key::RIGHT, _) if self.row + 1 < self.lines.len() => self.go_to(row + 1, 0),
            (key::UP, _) => self.go_to(row - 1, column),
            (key::DOWN, _) => self.go_to(row + 1, column),
            (key::PAGE_UP, _) => self.go_to(row - ROWS as isize, column),
            (key::PAGE_DOWN, _) => self.go_to(row + ROWS as isize, column),
            (key::HOME, _) => self.column = 0,
            (key::END, _) => self.column = self.lines[self.row].len(),
            (key::DELETE, _) => self.delete(),
            (key::BACKSPACE, _) => {
                if self.back() {
                    self.delete();
                }
            }
            (_, Some('\t')) => (0..4 - column % 4).for_each(|_| self.insert(' ')),
            (_, Some(c)) if mods & CTRL == 0 => self.insert(c),
            _ => {}
        }
        self.scroll_to_cursor();
    }

    fn title(&self) -> String {
        let name = if self.path.is_empty() { "Untitled" } else { &self.path };
        format!("{}{name} - Editor", if self.changed { "* " } else { "" })
    }
    fn draw(&self, w: &mut Window) {
        let (width, size) = (w.w, rect(0, 0, w.w, w.h));
        let mut c = w.canvas();
        c.fill(size, color::PAPER);
        for (y, line) in self.lines.iter().skip(self.top).take(ROWS).enumerate() {
            for (x, &ch) in line.iter().skip(self.left).take(COLUMNS).enumerate() {
                let ch = if ch == '\t' { ' ' } else { ch };
                c.glyph(MARGIN + x as i32 * CW, TOP + y as i32 * CH, ch, color::INK);
            }
        }
        if (self.top..self.top + ROWS).contains(&self.row) && self.column >= self.left && self.asking.is_none() {
            let (x, y) = ((self.column - self.left) as i32, (self.row - self.top) as i32);
            c.fill(rect(MARGIN + x * CW - 1, TOP + y * CH, 1, CH), color::ACCENT);
        }
        c.fill(rect(0, TEXT_H, width, STATUS_H), color::PANEL);
        let y = TEXT_H + 4;
        if let Some((kind, answer)) = &self.asking {
            let question = if *kind == Asking::Open { "Open: " } else { "Save as: " };
            let x = c.text(MARGIN, y, question, color::ACCENT);
            let x = c.text(x, y, answer, color::INK);
            c.fill(rect(x, y, 2, CH), color::ACCENT);
        } else {
            let place = format!("{}:{}", self.row + 1, self.column + 1);
            let at = width - MARGIN - text_width(&place);
            c.text(at, y, &place, color::FAINT);
            let ink = if self.warned || self.status.starts_with("NOT") { color::DANGER } else { color::INK };
            c.clipped(rect(0, TEXT_H, at - CW, STATUS_H)).text(MARGIN, y, &self.status, ink);
        }
        w.present();
    }
}

fn main(args: &str) -> i64 {
    let mut w = Window::open("Editor", COLUMNS as i32 * CW + 2 * MARGIN, TEXT_H + STATUS_H).unwrap();
    w.set_menus(MENUS).unwrap();
    let mut e = Editor::empty();
    if !args.trim().is_empty() {
        e.open(args.trim());
    }
    let mut title = String::new();
    loop {
        if e.title() != title {
            title = e.title().to_string();
            w.set_title(&title);
        }
        e.draw(&mut w);
        let mut next = w.event(FOREVER);
        // Handle everything that has arrived before drawing again.
        while let Some(event) = next {
            match event {
                Event::Key { code, ch, mods } => e.key(code, ch, mods),
                Event::Menu(id) => e.key(0, MENU_KEYS.get(id as usize - 1).copied(), CTRL),
                Event::Down { x, y } | Event::Drag { x, y } if (y as i32) < TEXT_H => {
                    let row = (y as i32 - TOP).max(0) / CH;
                    let column = (x as i32 - MARGIN + CW / 2).max(0) / CW;
                    e.go_to(e.top as isize + row as isize, e.left + column as usize);
                }
                Event::Wheel { by: n, .. } => {
                    e.top = e.top.saturating_add_signed(3 * n as isize).min(e.lines.len() - 1);
                }
                Event::Close if e.may_discard() => return 0,
                _ => {}
            }
            next = w.event(0);
        }
    }
}
