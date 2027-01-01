//! Small text files that belong to the application.
//!
//! On Cerne they are in /disk/data/<id>, on PCs in the user's data directory.
use alloc::{format, string::String};

pub(crate) fn set_app(id: &'static str) {
    crate::state::store(|s| s.app.set(id));
}
fn checked(name: &str) -> Result<&str, String> {
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if name.is_empty() || name.len() > 40 || name.starts_with('.') || !name.chars().all(fine) {
        return Err(format!("{name:?} cannot be a file name"));
    }
    Ok(name)
}

/// None if nothing has been saved under this name.
pub fn load(name: &str) -> Option<String> {
    imp::load(checked(name).ok()?)
}
/// Replaces what was there. The error is a message for the user.
pub fn save(name: &str, text: &str) -> Result<(), String> {
    imp::save(checked(name)?, text)
}

#[cfg(target_os = "none")]
mod imp {
    use super::*;

    fn dir() -> String {
        format!("/disk/data/{}", crate::state::store(|s| s.app.get()))
    }
    pub fn load(name: &str) -> Option<String> {
        let path = format!("{}/{name}", dir());
        // A copy is there only if saving was interrupted, and then it may be
        // the only complete one.
        let read = |p: &str| user::read_file(p, 1 << 20).ok().and_then(|d| String::from_utf8(d).ok());
        let whole = |t: String| t.strip_suffix(END).map(String::from);
        read(&path).and_then(whole).or_else(|| read(&format!("{path}~")).and_then(whole))
    }
    /// Marks a file as complete
    const END: &str = "\u{4}";

    pub fn save(name: &str, text: &str) -> Result<(), String> {
        let path = format!("{}/{name}", dir());
        let copy = format!("{path}~");
        let data = format!("{text}{END}");
        for d in ["/disk/data", &dir()] {
            match user::mkdir(d) {
                Ok(()) | Err(user::Errno::Exists) => {}
                Err(e) => return Err(format!("{d}: {e:?}")),
            }
        }
        user::write_file(&copy, data.as_bytes())
            .and_then(|_| user::write_file(&path, data.as_bytes()))
            .and_then(|_| user::unlink(&copy))
            .map_err(|e| format!("{path}: {e:?}"))
    }
}

#[cfg(not(target_os = "none"))]
mod imp {
    use super::*;
    use std::{env, fs, path::PathBuf};

    fn dir() -> Option<PathBuf> {
        let base = env::var_os("SEIVA_DATA")
            .or_else(|| env::var_os(if cfg!(windows) { "APPDATA" } else { "XDG_DATA_HOME" }))
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
        Some(base.join("seiva").join(crate::state::store(|s| s.app.get())))
    }
    pub fn load(name: &str) -> Option<String> {
        fs::read_to_string(dir()?.join(name)).ok()
    }
    pub fn save(name: &str, text: &str) -> Result<(), String> {
        let dir = dir().ok_or("no home directory")?;
        let (path, copy) = (dir.join(name), dir.join(format!("{name}~")));
        fs::create_dir_all(&dir)
            .and_then(|_| fs::write(&copy, text))
            .and_then(|_| fs::rename(&copy, &path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}
