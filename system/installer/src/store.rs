//! Reading discs, and the files in /disk/apps.
//!
//! /disk/apps/<id>/<id> is the program and /disk/apps/<id>/manifest describes
//! it. The manifest is written last and removed first: without it, an
//! application does not count as installed.
use package::{iso, Manifest};
use seiva::prelude::*;
use core::result::Result;
use user::*;

pub type App = Manifest;
const APPS: &str = "/disk/apps";
const DRIVE: &str = "/dev/cdrom";

#[derive(Clone)]
pub enum Disc {
    Empty,
    /// Why it cannot be installed
    Unusable(String),
    Package(App),
}

pub fn has_disk() -> bool {
    open("/disk", O_READ).and_then(close).is_ok()
}
fn devices() -> Vec<(String, u64)> {
    list_dir("/dev").unwrap_or_default().into_iter().map(|(name, _, size)| (name, size)).collect()
}
/// (name, MiB)
pub fn first_disk() -> Option<(String, u64)> {
    devices().into_iter().find(|d| d.0.starts_with("disk")).map(|(name, size)| (name, size >> 20))
}
pub fn prepare(name: &str) -> Result<(), String> {
    prepare_disk(name).map_err(|e| match e {
        Errno::Exists => format!("{name} is not empty, so it was left alone."),
        Errno::NoSpace => format!("{name} is too small."),
        e => format!("Setting up {name} failed: {e:?}"),
    })
}

/// 0 without a disc
pub fn disc_size() -> u64 {
    devices().into_iter().find(|d| d.0 == "cdrom").map_or(0, |d| d.1)
}
fn read_package() -> Result<Vec<u8>, String> {
    let fd = open(DRIVE, O_READ).map_err(|e| format!("The CD drive does not work: {e:?}"))?;
    let read_at = |at: u64, mut buf: &mut [u8]| -> Result<(), Errno> {
        seek(fd, at)?;
        while !buf.is_empty() {
            match read(fd, buf)? {
                0 => return Err(Errno::Io), // past the end
                n => buf = &mut buf[n..],
            }
        }
        Ok(())
    };
    let data = iso::read_package(read_at, package::MAX_PACKAGE);
    let _ = close(fd);
    match data {
        Ok(Some(data)) => Ok(data),
        Ok(None) => Err("This disc does not contain an application for Cerne.".into()),
        Err(e) => Err(format!("The disc cannot be read: {e:?}")),
    }
}
pub fn read_disc() -> Disc {
    if disc_size() == 0 {
        return Disc::Empty;
    }
    let manifest = read_package().and_then(|data| package::parse(&data).map(|p| p.manifest));
    manifest.map_or_else(Disc::Unusable, Disc::Package)
}

pub fn installed() -> Vec<App> {
    let dirs = list_dir(APPS).unwrap_or_default().into_iter().filter(|d| d.1);
    dirs.filter_map(|(id, ..)| {
        let text = read_text(&format!("{APPS}/{id}/manifest")).ok()?;
        Manifest::parse(&text).ok().filter(|m| m.id == id)
    })
    .collect()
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

/// Install what is on the disc now: it may have been changed since it was shown,
/// so everything is read and checked again.
pub fn install() -> Result<App, String> {
    let data = read_package()?;
    let p = package::parse(&data)?;
    let id = &p.manifest.id;
    let dir = format!("{APPS}/{id}");
    let (program, manifest) = (format!("{dir}/{id}"), format!("{dir}/manifest"));
    let steps = || {
        directory(APPS)?;
        directory(&dir)?;
        delete(&manifest)?;
        write_file(&program, p.program)?;
        // Trust the disk no more than the disc.
        if read_file(&program, package::MAX_PROGRAM)? != p.program {
            return Err(Errno::Io);
        }
        write_file(&manifest, p.manifest.to_text().as_bytes())
    };
    steps().map_err(|e: Errno| {
        let _ = (delete(&manifest), delete(&program), unlink(&dir));
        match e {
            Errno::NoSpace => "The disk is full. Nothing was installed.".into(),
            e => format!("Writing to the disk failed: {e:?}"),
        }
    })?;
    Ok(p.manifest)
}

pub fn remove(id: &str) -> Result<(), String> {
    let dir = format!("{APPS}/{id}");
    delete(&format!("{dir}/manifest"))
        .and_then(|_| delete(&format!("{dir}/{id}")))
        .and_then(|_| unlink(&dir))
        .map_err(|e| format!("Removing {id} failed: {e:?}"))
}
pub fn start(id: &str) -> Result<(), String> {
    reap(); // applications that have ended
    spawn(&format!("{APPS}/{id}/{id}"), "").map(drop).map_err(|e| format!("{id} does not start: {e:?}"))
}
