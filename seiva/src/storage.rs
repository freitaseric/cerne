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

/// Marks a file as complete
#[cfg(any(target_os = "none", test))]
const END: &str = "\u{4}";

/// Writes `data` to `path` by way of `path~`, so that one of the two is always
/// complete. The caller removes the copy afterwards.
#[cfg(any(target_os = "none", test))]
fn replace<E>(
    path: &str,
    data: &str,
    read: impl Fn(&str) -> Option<String>,
    mut write: impl FnMut(&str, &str) -> Result<(), E>,
) -> Result<(), E> {
    let copy = format!("{path}~");
    let whole = |p: &str| read(p).is_some_and(|t| t.ends_with(END));
    // Left alone if it is the only complete one: writing starts by emptying it.
    if whole(path) || !whole(&copy) {
        write(&copy, data)?;
    }
    write(path, data)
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
        let whole = |t: String| t.strip_suffix(END).map(String::from);
        read(&path)
            .and_then(whole)
            .or_else(|| read(&format!("{path}~")).and_then(whole))
    }
    fn read(path: &str) -> Option<String> {
        user::read_file(path, 1 << 20)
            .ok()
            .and_then(|d| String::from_utf8(d).ok())
    }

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
        replace(&path, &data, read, |p, d| user::write_file(p, d.as_bytes()))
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
            .or_else(|| {
                env::var_os(if cfg!(windows) {
                    "APPDATA"
                } else {
                    "XDG_DATA_HOME"
                })
            })
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
        Some(
            base.join("seiva")
                .join(crate::state::store(|s| s.app.get())),
        )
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    #[test]
    fn two_power_cuts_in_a_row_keep_a_complete_file() {
        // The first cut left the file half written and the copy complete.
        let disk = RefCell::new(HashMap::from([
            ("f".into(), "ne".into()),
            ("f~".into(), format!("old{END}")),
        ]));
        // The second one comes during the next save, at each of its writes.
        for cut in 0..2 {
            let after = RefCell::new(disk.borrow().clone());
            let mut writes = 0;
            let result = replace(
                "f",
                &format!("newer{END}"),
                |p| after.borrow().get(p).cloned(),
                |p, d| {
                    let torn = writes == cut;
                    writes += 1;
                    let kept = if torn { &d[..2] } else { d };
                    after
                        .borrow_mut()
                        .insert(String::from(p), String::from(kept));
                    if torn {
                        Err(())
                    } else {
                        Ok(())
                    }
                },
            );
            assert!(
                result.is_ok() || after.borrow().values().any(|t| t.ends_with(END)),
                "cut at write {cut}"
            );
        }
    }
}
