//! Reading packages, and the files in /disk/apps.
//!
//! /disk/apps/<id>/manifest describes an application and says which of the two
//! slots, "a" or "b", has its program: /disk/apps/<id>/<slot>/<id>. An update
//! goes to the other slot and counts only once the manifest names it, so
//! whatever goes wrong before, the old version still works.
extern crate alloc;

use alloc::rc::Rc;
use core::result::Result;
use package::{Manifest, Package};
use seiva::prelude::*;
use user::*;

const APPS: &str = "/disk/apps";
/// Instead of a path: the disc in the CD drive
pub const DISC: &str = "/cdrom";

#[derive(Clone)]
pub struct App {
    pub manifest: Manifest,
    slot: &'static str,
}

pub fn has_disk() -> bool {
    open("/disk", O_READ).and_then(close).is_ok()
}
/// (name, MiB)
pub fn first_disk() -> Option<(String, u64)> {
    let all = list_dir("/dev").unwrap_or_default();
    all.into_iter().find(|d| d.0.starts_with("disk")).map(|(name, _, size)| (name, size >> 20))
}
pub fn prepare(name: &str) -> Result<(), String> {
    prepare_disk(name).map_err(|e| match e {
        Errno::Exists => format!("{name} is not empty, so it was left alone."),
        Errno::NoSpace => format!("{name} is too small."),
        e => format!("Setting up {name} failed: {e:?}"),
    })
}

/// The bytes of a package, checked
pub fn read_package(path: &str) -> Result<Vec<u8>, String> {
    // Files names packages on the disc /cdrom/<name>.
    let data = if path.starts_with(DISC) {
        read_disc_package()?
    } else {
        read_file(path, package::MAX_PACKAGE).map_err(|e| format!("{path} cannot be read: {e:?}"))?
    };
    package::parse(&data)?;
    Ok(data)
}

pub fn find(id: &str) -> Option<App> {
    let text = read_text(&format!("{APPS}/{id}/manifest")).ok()?;
    let manifest = Manifest::parse(&text).ok().filter(|m| m.id == id)?;
    Some(App { manifest, slot: if text.lines().any(|l| l == "slot = b") { "b" } else { "a" } })
}
pub fn installed() -> Vec<App> {
    list_dir(APPS).unwrap_or_default().into_iter().filter(|d| d.1).filter_map(|d| find(&d.0)).collect()
}

fn directory(path: &str) -> user::Result<()> {
    match mkdir(path) {
        Err(Errno::Exists) => Ok(()),
        other => other,
    }
}
fn delete(path: &str) -> user::Result<()> {
    match unlink(path) {
        Err(Errno::NotFound) => Ok(()),
        other => other,
    }
}
fn clear_slot(id: &str, slot: &str) -> user::Result<()> {
    let dir = format!("{APPS}/{id}/{slot}");
    match delete(&format!("{dir}/{id}")) {
        Err(Errno::NotDir) => Ok(()),
        other => other,
    }
    .and_then(|_| delete(&dir))
}

/// An installation in progress. Unless it reaches the end, dropping it removes
/// what it has written.
pub struct Installation {
    data: Rc<Vec<u8>>,
    manifest: Manifest,
    slot: &'static str,
    old: Option<App>,
    in_menu: bool,
    fd: Option<u64>,
    written: usize,
    finished: bool,
}

const PIECE: usize = 16 << 10;

fn explain(e: Errno) -> String {
    match e {
        Errno::NoSpace => "The disk is full.".into(),
        e => format!("Writing to the disk failed: {e:?}"),
    }
}

impl Installation {
    pub fn begin(data: Rc<Vec<u8>>, in_menu: bool) -> Result<Self, String> {
        let manifest = package::parse(&data)?.manifest;
        let old = find(&manifest.id);
        let slot = if old.as_ref().is_some_and(|o| o.slot == "a") { "b" } else { "a" };
        let id = manifest.id.clone();
        let mut new = Self { data, manifest, slot, old, in_menu, fd: None, written: 0, finished: false };
        let open_program = || {
            directory(APPS)?;
            directory(&format!("{APPS}/{id}"))?;
            clear_slot(&id, slot)?; // left over from an interrupted attempt
            directory(&format!("{APPS}/{id}/{slot}"))?;
            open(&format!("{APPS}/{id}/{slot}/{id}"), O_WRITE | O_CREATE)
        };
        new.fd = Some(open_program().map_err(explain)?);
        Ok(new)
    }
    /// Do a small part of the work. Returns (done, total) in bytes; afterwards
    /// the application is installed if they are equal.
    pub fn step(&mut self) -> Result<(usize, usize), String> {
        // Checked when this began, and ours alone since then
        let Package { program, .. } = package::parse_unchecked(&self.data);
        let total = program.len();
        if self.written < total {
            let piece = &program[self.written..total.min(self.written + PIECE)];
            write_all(self.fd.unwrap(), piece).map_err(explain)?;
            self.written += piece.len();
            // Everything but the last step, which makes it count
            return Ok((self.written.min(total - 1), total));
        }
        let _ = self.fd.take().map(close);
        let id = &self.manifest.id;
        // Trust the disk no more than the package.
        if read_file(&format!("{APPS}/{id}/{}/{id}", self.slot), package::MAX_PROGRAM).map_err(explain)? != program {
            return Err("The disk did not keep what was written to it.".into());
        }
        let menu = if self.in_menu { "yes" } else { "no" };
        let text = format!("{}slot = {}\nmenu = {menu}\n", self.manifest.to_text(), self.slot);
        write_file(&format!("{APPS}/{id}/manifest"), text.as_bytes()).map_err(explain)?;
        self.finished = true;
        if let Some(old) = &self.old {
            let _ = clear_slot(id, old.slot); // harmless if it stays
        }
        Ok((total, total))
    }
}
impl Drop for Installation {
    fn drop(&mut self) {
        let _ = self.fd.take().map(close);
        if !self.finished {
            let id = &self.manifest.id;
            let _ = clear_slot(id, self.slot);
            // Succeeds only if nothing else is in there
            let _ = unlink(&format!("{APPS}/{id}"));
        }
    }
}

pub fn remove(id: &str) -> Result<(), String> {
    delete(&format!("{APPS}/{id}/manifest"))
        .and_then(|_| clear_slot(id, "a"))
        .and_then(|_| clear_slot(id, "b"))
        .and_then(|_| unlink(&format!("{APPS}/{id}")))
        .map_err(|e| format!("Removing {id} failed: {e:?}"))
}
pub fn start(id: &str) -> Result<(), String> {
    reap(); // applications that have ended
    let app = find(id).ok_or_else(|| format!("{id} is not installed"))?;
    spawn(&format!("{APPS}/{id}/{}/{id}", app.slot), "").map(drop).map_err(|e| format!("{id} does not start: {e:?}"))
}
pub fn open_wizard(path: &str) -> Result<(), String> {
    reap();
    spawn("/bin/installer", path).map(drop).map_err(|e| format!("The installer does not start: {e:?}"))
}
