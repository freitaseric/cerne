//! What the kernel says about the disks and the installation
use core::result::Result;
use seiva::prelude::*;
use setup::Contents;
use user::*;

#[derive(Clone)]
pub struct Disk {
    pub name: String,
    pub size: String,
    pub contents: Option<Contents>,
    /// Why it cannot be chosen
    pub problem: Option<String>,
}

#[derive(Clone, PartialEq)]
pub enum Status {
    /// Installing is not possible, for this reason.
    Impossible(&'static str),
    Ready,
    /// (sectors done, in total)
    Writing(u32, u32),
    Done,
    Failed(String),
}

fn report() -> String {
    read_text("/sys/install").unwrap_or_default()
}

pub fn status() -> Status {
    let report = report();
    let words: Vec<&str> = report.lines().next().unwrap_or("").split(' ').collect();
    let number = |i: usize| words.get(i).and_then(|w| w.parse().ok()).unwrap_or(0);
    match words[0] {
        "ready" => Status::Ready,
        "writing" => Status::Writing(number(2), number(3)),
        "done" => Status::Done,
        "failed" => Status::Failed(words[1..].join(": ")),
        "bios" => Status::Impossible(
            "This computer was started by its BIOS. Cerne can be installed only on computers with UEFI, and only if they were started that way from the installation medium. If this one has UEFI, turn off \"legacy\" or \"CSM\" in its settings.",
        ),
        "unknown" => Status::Impossible(
            "Cerne cannot tell which disk is the installation medium, so it does not touch any. Write the image to the medium once more, as it is and not as a file, and start from it again.",
        ),
        _ => Status::Impossible(
            "This is not the installation medium. To install Cerne on a disk, or once more on this one, start the computer from the medium and open this program there.",
        ),
    }
}

fn look(name: &str, sectors: u64) -> user::Result<Contents> {
    let fd = open(&format!("/dev/{name}"), O_READ)?;
    let result = setup::look(sectors, |at, mut buf| {
        seek(fd, at * 512)?;
        while !buf.is_empty() {
            match read(fd, buf)? {
                0 => return Err(Errno::Io),
                n => buf = &mut buf[n..],
            }
        }
        Ok(())
    });
    let _ = close(fd);
    result
}

pub fn all() -> Vec<Disk> {
    let describe = |line: &str| {
        let mut words = line.split(' ');
        let (name, sectors, verdict) = (words.next()?, words.next()?.parse::<u64>().ok()?, words.next()?);
        let mib = sectors >> 11;
        Some(Disk {
            name: name.into(),
            size: if mib < 10 << 10 { format!("{mib} MiB") } else { format!("{} GiB", mib >> 10) },
            contents: if verdict == "removable" { None } else { look(name, sectors).ok() },
            problem: match verdict {
                "ok" => None,
                "small" => Some("It is too small.".into()),
                "medium" => Some("This is the installation medium.".into()),
                "removable" => Some("Cerne is not installed on removable disks.".into()),
                "unreadable" => Some("It cannot be read. It may be defective.".into()),
                other => Some(format!("It cannot be used: {other}.")),
            },
        })
    };
    report().lines().skip(1).filter_map(describe).collect()
}

/// Erases the disk. On an error, nothing has been written yet.
pub fn install(name: &str) -> Result<(), String> {
    install_disk(name).map_err(|e| match e {
        Errno::NotFound => format!("There is no {name} any more."),
        Errno::NoSpace => format!("{name} is too small."),
        Errno::Busy => "Another installation is running.".into(),
        Errno::Denied => format!("Cerne cannot be installed on {name}."),
        e => format!("{name} cannot be used: {e:?}"),
    })
}
