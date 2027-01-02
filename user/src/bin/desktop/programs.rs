//! What can be started: the system's programs, and those that are installed.
use alloc::{format, string::String, vec::Vec};
use user::*;

const SYSTEM: [(&str, &str); 7] = [
    ("Terminal", "/bin/terminal"),
    ("Editor", "/bin/editor"),
    ("Files", "/bin/files"),
    ("Calculator", "/bin/calculator"),
    ("Monitor", "/bin/monitor"),
    ("Installer", "/bin/installer"),
    ("Install Cerne", "/bin/setup"),
];
const INSTALLED: &str = "/disk/apps";
/// More than that are not listed.
const MAX_INSTALLED: usize = 256;

#[derive(Clone, PartialEq)]
pub struct Program {
    /// The file of a program in /bin, or an installed one's folder in
    /// `INSTALLED`. Empty if it is somewhere else, and cannot be started here.
    pub id: String,
    pub name: String,
}

/// What an installed program's manifest says
struct Installed {
    program: Program,
    file: String,
    hidden: bool,
}
fn installed(id: &str) -> Option<Installed> {
    // An application without manifest was not installed completely.
    let manifest = read_text(&format!("{INSTALLED}/{id}/manifest")).ok()?;
    let value = |key| manifest.lines().find_map(|l| l.strip_prefix(key));
    let slot = value("slot = ").unwrap_or("a");
    Some(Installed {
        program: Program { id: id.into(), name: value("name = ").unwrap_or(id).into() },
        file: format!("{INSTALLED}/{id}/{slot}/{id}"),
        hidden: value("menu = ") == Some("no"),
    })
}

fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
}

impl Program {
    pub fn all_of_system() -> impl Iterator<Item = Self> {
        SYSTEM.into_iter().map(|(name, id)| Self { id: id.into(), name: name.into() })
    }
    pub fn all_installed() -> Vec<Self> {
        let folders = list_dir(INSTALLED).unwrap_or_default().into_iter().filter(|f| f.1);
        let all = folders.filter_map(|(id, ..)| installed(&id)).filter(|i| !i.hidden);
        all.map(|i| i.program).take(MAX_INSTALLED).collect()
    }
    /// None if there is no such program any more
    pub fn find(id: &str) -> Option<Self> {
        let Some(name) = id.strip_prefix("/bin/") else { return Some(installed(id)?.program) };
        file_info(id).ok()?;
        let known = SYSTEM.iter().find(|s| s.1 == id);
        Some(Self { id: id.into(), name: known.map_or_else(|| capitalized(name), |s| s.0.into()) })
    }
    /// The program that a process runs. All there is to go by is its file's
    /// name, which is also that of an installed program's folder.
    pub fn of_process(pid: u64) -> Self {
        let tasks = read_text("/sys/tasks").unwrap_or_default();
        let task = tasks.lines().find(|l| l.split_whitespace().next().and_then(|p| p.parse().ok()) == Some(pid));
        let name = task.and_then(|l| l.split(' ').next_back()).unwrap_or("program");
        let found = Self::find(&format!("/bin/{name}")).or_else(|| Self::find(name));
        found.unwrap_or_else(|| Self { id: String::new(), name: capitalized(name) })
    }
    pub fn is_installed(&self) -> bool {
        !self.id.is_empty() && !self.id.starts_with('/')
    }
    /// The file to run now. An update moves an installed program.
    pub fn file(&self) -> Option<String> {
        if self.id.starts_with('/') { Some(self.id.clone()) } else { Some(installed(&self.id)?.file) }
    }
}
