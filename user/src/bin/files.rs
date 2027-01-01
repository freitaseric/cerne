//! A file browser. Opens files in the editor.
#![no_std]
#![no_main]
extern crate alloc;
use alloc::{format, string::String, vec::Vec};
use user::ui::{color, key, rect, text_width, Event, Window, CH};
use user::*;

entry!(main);

const W: i32 = 460;
const ROWS: usize = 18;
const ROW_H: i32 = 20;
const HEAD: i32 = 28;
const FOOT: i32 = 24;
const DOUBLE_CLICK_MS: u64 = 500;
const HELP: &str = "Enter open  Backspace up  Del delete  F5 reload";
/// Not a real directory: the package on the disc in the CD drive
const CD: &str = "/cdrom";
const CD_HELP: &str = "Enter install  C copy to /disk  Backspace up";

struct Files {
    dir: String,
    entries: Vec<(String, bool, u64)>,
    selected: usize,
    top: usize,
    status: String,
    /// Name that a second Del deletes
    deleting: Option<String>,
}

impl Files {
    fn load(&mut self) {
        if self.dir == CD {
            self.entries.clear();
            self.status = CD_HELP.into();
            match read_disc_package().and_then(|d| package::parse(&d).map(|p| (p.manifest.file_name(), d.len()))) {
                Ok((name, size)) => self.entries.push((name, false, size as u64)),
                Err(e) => self.status = e,
            }
            return self.select(0);
        }
        match list_dir(&self.dir) {
            Ok(mut e) => {
                if self.dir == "/" && disc_size() > 0 {
                    e.insert(0, (CD[1..].into(), true, 0));
                }
                self.entries = e;
            }
            Err(e) => {
                self.entries.clear();
                self.status = format!("Cannot read {}: {e:?}", self.dir);
            }
        }
        self.select(self.selected);
    }
    fn select(&mut self, i: usize) {
        self.selected = i.min(self.entries.len().saturating_sub(1));
        self.top = self.top.clamp((self.selected + 1).saturating_sub(ROWS), self.selected);
    }
    fn go(&mut self, dir: String) {
        self.dir = dir;
        (self.selected, self.top, self.status) = (0, 0, HELP.into());
        self.load();
    }
    fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.dir.trim_end_matches('/'))
    }
    fn up(&mut self) {
        let end = self.dir.rfind('/').unwrap_or(0).max(1);
        let parent = self.dir[..end].into();
        self.go(parent);
    }
    fn open(&mut self) {
        let Some((name, is_dir, _)) = self.entries.get(self.selected) else { return };
        let path = self.path(name);
        if *is_dir {
            self.go(path);
        } else {
            let program = if name.ends_with(package::EXTENSION) { "/bin/installer" } else { "/bin/editor" };
            if let Err(e) = spawn(program, &path) {
                self.status = format!("Cannot start {program}: {e:?}");
            }
        }
    }
    /// Keep the package from the disc as a file.
    fn copy(&mut self) {
        let Some((name, ..)) = self.entries.first().filter(|_| self.dir == CD) else { return };
        let to = format!("/disk/{name}");
        self.status = match read_disc_package().map(|d| write_file(&to, &d)) {
            Ok(Ok(())) => format!("Copied to {to}"),
            Ok(Err(e)) => {
                let _ = unlink(&to);
                format!("Cannot copy to {to}: {e:?}")
            }
            Err(e) => e,
        };
    }
    fn delete(&mut self) {
        if self.dir == CD {
            return;
        }
        let Some((name, ..)) = self.entries.get(self.selected).cloned() else { return };
        if self.deleting.as_ref() != Some(&name) {
            self.status = format!("Press Del again to delete {name}");
            self.deleting = Some(name);
            return;
        }
        self.status = match unlink(&self.path(&name)) {
            Ok(()) => format!("Deleted {name}"),
            Err(e) => format!("Cannot delete {name}: {e:?}"),
        };
        self.deleting = None;
        self.load();
    }
    fn draw(&self, w: &mut Window) {
        let size = rect(0, 0, w.w, w.h);
        let mut c = w.canvas();
        c.fill(size, color::PAPER);
        c.fill(rect(0, 0, W, HEAD), color::PANEL);
        c.button(rect(4, 3, 40, HEAD - 6), "Up", false);
        c.text(54, 6, &self.dir, color::INK);
        for (i, (name, is_dir, size)) in self.entries.iter().enumerate().skip(self.top).take(ROWS) {
            let y = HEAD + (i - self.top) as i32 * ROW_H;
            if i == self.selected {
                c.fill(rect(0, y, W, ROW_H), color::SELECTED);
            }
            let ink = if *is_dir { color::ACCENT } else { color::INK };
            let x = c.clipped(rect(0, y, W - 90, ROW_H)).text(10, y + 2, name, ink);
            if *is_dir {
                c.text(x, y + 2, "/", ink);
            } else {
                let size = format!("{size}");
                c.text(W - 10 - text_width(&size), y + 2, &size, color::FAINT);
            }
        }
        if self.entries.is_empty() {
            c.text(10, HEAD + 4, "(empty)", color::FAINT);
        }
        let y = HEAD + ROWS as i32 * ROW_H;
        c.fill(rect(0, y, W, FOOT), color::PANEL);
        c.text(10, y + (FOOT - CH) / 2, &self.status, if self.deleting.is_some() { color::DANGER } else { color::FAINT });
        w.present();
    }
}

fn main(args: &str) -> i64 {
    let mut w = Window::open("Files", W, HEAD + ROWS as i32 * ROW_H + FOOT).unwrap();
    let mut f = Files { dir: String::new(), entries: Vec::new(), selected: 0, top: 0, status: HELP.into(), deleting: None };
    f.go(if args.starts_with('/') { args.into() } else { "/".into() });
    let mut last_click = (0, usize::MAX);
    loop {
        f.draw(&mut w);
        let event = w.event(FOREVER);
        reap(); // editors that have been closed
        let Some(event) = event else { continue };
        if f.deleting.is_some() && matches!(event, Event::Key { code, .. } if code != key::DELETE)
            || matches!(event, Event::Down { .. })
        {
            f.deleting = None;
            f.status = HELP.into();
        }
        match event {
            Event::Close => return 0,
            Event::Focus(true) if f.dir == CD => {}
            Event::Focus(true) => f.load(), // others may have changed something
            Event::Wheel { by: n, .. } => {
                let most = f.entries.len().saturating_sub(ROWS);
                f.top = f.top.saturating_add_signed(3 * n as isize).min(most);
            }
            Event::Key { code, ch, .. } => match code {
                _ if ch == Some('\n') => f.open(),
                _ if ch == Some('c') => f.copy(),
                0x3F => f.load(),
                key::BACKSPACE => f.up(),
                key::DELETE => f.delete(),
                key::UP => f.select(f.selected.saturating_sub(1)),
                key::DOWN => f.select(f.selected + 1),
                key::PAGE_UP => f.select(f.selected.saturating_sub(ROWS)),
                key::PAGE_DOWN => f.select(f.selected + ROWS),
                key::HOME => f.select(0),
                key::END => f.select(usize::MAX),
                _ => {}
            },
            Event::Down { x, y } => {
                let y = y as i32 - HEAD;
                if y < 0 {
                    if x < 44 {
                        f.up();
                    }
                    continue;
                }
                let i = f.top + (y / ROW_H) as usize;
                if y / ROW_H < ROWS as i32 && i < f.entries.len() {
                    let now = uptime_ms();
                    f.select(i);
                    if last_click.1 == i && now - last_click.0 < DOUBLE_CLICK_MS {
                        f.open();
                        last_click = (0, usize::MAX);
                    } else {
                        last_click = (now, i);
                    }
                }
            }
            _ => {}
        }
    }
}
