//! Installs the system on a disk. This is the only code that erases a disk with
//! something on it, so it decides itself whether it may; the program that asks,
//! system/setup, is not trusted to. It works only if the system was started from
//! the installation medium, where nothing else writes to any disk: none is
//! mounted or prepared. So no installed application can be running, either.
//!
//! The disk gets a partition that the firmware starts, large enough for two
//! copies of the system so that an update can keep the old one, and one for
//! /disk. The partition table comes last. Until then there is nothing to start,
//! and from then on everything is there, wherever the power fails.
use crate::drivers::{self, partition, BlockDevice, Device, SECTOR};
use crate::multiboot::BootInfo;
use crate::sync::SpinLock;
use crate::{arch, fs, log, mm, sched};
use abi::Errno;
use alloc::{boxed::Box, format, string::String, sync::Arc, vec, vec::Vec};
use esp::{fat32, gpt};

const MIB: u64 = (1 << 20) / SECTOR as u64;
/// Where the partition for the firmware is, in sectors. Both ends of the disk
/// have a MiB for the partition table.
const SYSTEM: u64 = MIB;
const SYSTEM_SECTORS: u64 = 256 * MIB;
const DATA: u64 = SYSTEM + SYSTEM_SECTORS;
const SMALLEST: u64 = DATA + 64 * MIB + MIB;

/// What there is to install. It comes straight from the boot loader and not
/// from /bin, which every program can write to.
struct System {
    files: Vec<(String, &'static [u8])>,
    /// The partition we were started from
    medium: gpt::Guid,
}

/// How this computer was started
#[derive(Clone, Copy)]
enum Source {
    /// Not by UEFI
    Bios,
    Installed,
    /// From the medium, but nobody knows which disk that is.
    Unknown,
    Medium(&'static System),
}
static SOURCE: SpinLock<Source> = SpinLock::new(Source::Bios);

#[derive(Clone, Copy)]
enum Phase {
    Ready,
    /// (sectors done, in total)
    Writing(u64, u64),
    Done,
    Failed(Errno),
}
/// And the name of the disk
static PHASE: SpinLock<(Phase, String)> = SpinLock::new((Phase::Ready, String::new()));

/// Keep what the boot loader passed for installing the system, or free it. The
/// modules are needed, too, if `keeps_modules`; otherwise they are still to be freed.
pub fn init(boot: &BootInfo) {
    let extra = [boot.kernel_file, boot.loader_file];
    let source = if !boot.by_uefi {
        Source::Bios
    } else if extra[0] == [0; 2] {
        Source::Installed
    } else if boot.partition == [0; 16] {
        extra.iter().for_each(|&[start, end]| mm::frame::release_reserved(start, end));
        Source::Unknown
    } else {
        let bytes = |[start, end]: [u64; 2]| -> &'static [u8] {
            unsafe { core::slice::from_raw_parts(mm::phys_to_ptr(start), (end - start) as usize) }
        };
        let options: Vec<&str> = boot.command_line.as_str().split(' ').filter(|&o| o != boot::MEDIUM).collect();
        let options: &[u8] = Box::leak(options.join(" ").into_bytes().into_boxed_slice());
        let mut files = vec![
            (boot::LOADER.into(), bytes(extra[1])),
            (boot::KERNEL.into(), bytes(extra[0])),
            (boot::OPTIONS.into(), options),
        ];
        files.extend(boot.modules[..boot.module_count].iter().map(|m| (m.name.as_str().into(), bytes([m.start, m.end]))));
        Source::Medium(Box::leak(Box::new(System { files, medium: boot.partition })))
    };
    *SOURCE.lock() = source;
}

/// Were we started from the installation medium? Then disks are left alone.
pub fn is_medium() -> bool {
    matches!(*SOURCE.lock(), Source::Medium(_) | Source::Unknown)
}
pub fn keeps_modules() -> bool {
    matches!(*SOURCE.lock(), Source::Medium(_))
}

/// Why this disk must not be erased: a word for /sys/install, and the error
fn refusal(system: &System, disk: &dyn BlockDevice) -> Option<(&'static str, Errno)> {
    if disk.is_removable() {
        return Some(("removable", Errno::Denied));
    }
    match partition::list(disk) {
        // It could be the medium.
        Err(e) => return Some(("unreadable", e)),
        Ok(Some(found)) if found.iter().any(|p| p.id == system.medium) => return Some(("medium", Errno::Denied)),
        Ok(_) => {}
    }
    if fs::resolve("/disk").is_ok() {
        return Some(("used", Errno::Busy));
    }
    (disk.sectors() < SMALLEST).then_some(("small", Errno::NoSpace))
}

/// Begin to erase the disk of this name and to install the system on it. The
/// rest happens in a task of its own, which does not depend on the caller.
pub fn start(name: &str) -> Result<(), Errno> {
    let Source::Medium(system) = *SOURCE.lock() else { return Err(Errno::Denied) };
    let Some(Device::Block(disk)) = drivers::device(name) else { return Err(Errno::NotFound) };
    if let Some((_, e)) = refusal(system, &*disk) {
        return Err(e);
    }
    let name = String::from(name);
    let old = {
        let mut phase = PHASE.lock();
        if matches!(phase.0, Phase::Writing(..)) {
            return Err(Errno::Busy);
        }
        core::mem::replace(&mut *phase, (Phase::Writing(0, 1), name.clone()))
    };
    drop(old);
    let job = Box::into_raw(Box::new((system, name, disk)));
    sched::spawn("install", run, job as u64, None, vec![], vec![]).map(drop).inspect_err(|&e| {
        drop(unsafe { Box::from_raw(job) });
        PHASE.lock().0 = Phase::Failed(e);
    })
}

type Job = (&'static System, String, Arc<dyn BlockDevice>);
extern "C" fn run(job: u64) -> ! {
    {
        let (system, name, disk) = *unsafe { Box::from_raw(job as *mut Job) };
        log!("installing on {name}");
        let result = write(system, &disk);
        log!("installing on {name}: {result:?}");
        PHASE.lock().0 = result.map_or_else(Phase::Failed, |_| Phase::Done);
    }
    sched::exit(0)
}

/// Random enough to tell disks apart: depends on when somebody pressed a button.
fn new_ids<const N: usize>() -> [gpt::Guid; N] {
    let mut state = arch::cycles() ^ fs::cfs::now() << 32;
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let x = (state ^ state >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        (x ^ x >> 31) as u128
    };
    [0; N].map(|_| gpt::random_id((next() << 64 | next()).to_le_bytes()))
}

fn write(system: &System, disk: &Arc<dyn BlockDevice>) -> Result<(), Errno> {
    // Whatever can be wrong with the plan shows before the first write.
    let files: Vec<(&str, &[u8])> = system.files.iter().map(|(path, data)| (path.as_str(), *data)).collect();
    let volume = fat32::Volume::new(SYSTEM_SECTORS, &files).map_err(|e| {
        log!("cannot install: {e}");
        Errno::NoSpace
    })?;
    let sectors = disk.sectors();
    let data_sectors = (sectors - MIB - DATA) / MIB * MIB;
    let [id, system_id, data_id] = new_ids();
    let parts = [
        gpt::Partition { kind: gpt::EFI_SYSTEM, id: system_id, name: "Cerne system", first: SYSTEM, sectors: SYSTEM_SECTORS },
        gpt::Partition { kind: gpt::CERNE, id: data_id, name: "Cerne files", first: DATA, sectors: data_sectors },
    ];
    let table = gpt::table(sectors, id, &parts).map_err(|_| Errno::NoSpace)?;

    let mut total = 0;
    let _ = volume.write(SYSTEM, |_, data| {
        total += 2 * (data.len() / SECTOR) as u64; // written, and read again
        Ok::<_, ()>(())
    });
    let mut done = 0;
    let mut in_pieces = |at: u64, data: &[u8], f: &mut dyn FnMut(u64, &[u8]) -> Result<(), Errno>| {
        let mut at = at;
        for piece in data.chunks(128 << 10) {
            f(at, piece)?;
            at += (piece.len() / SECTOR) as u64;
            done += (piece.len() / SECTOR) as u64;
            PHASE.lock().0 = Phase::Writing(done, total);
        }
        Ok(())
    };

    // First of all, nothing of what was there may count any more: its partition
    // tables are at both ends.
    let zeros = [0; SECTOR].repeat(64);
    for at in (0..MIB).chain(sectors - MIB..sectors).step_by(64) {
        disk.write(at, &zeros)?;
    }
    disk.flush()?;

    volume.write(SYSTEM, |at, data| in_pieces(at, data, &mut |at, data| disk.write(at, data)))?;
    let files = partition::Partition::new(disk.clone(), DATA, data_sectors);
    files.write(0, &fs::cfs::marker())?;
    drop(fs::cfs::mount(files)?);
    disk.flush()?;

    // A disk that does not keep what it is given must not look installed.
    let mut found = Vec::new();
    volume.write(SYSTEM, |at, data| {
        in_pieces(at, data, &mut |at, data| {
            found.resize(data.len(), 0);
            disk.read(at, &mut found)?;
            if found == data { Ok(()) } else { Err(Errno::Io) }
        })
    })?;

    for (at, part) in &table {
        disk.write(*at, part)?;
        disk.flush()?;
    }
    Ok(())
}

/// /sys/install. First how things are, in one line: `bios`, `installed`, `unknown`
/// (from the medium, but which disk is it?), `ready`, `writing <disk> <done> <total>`,
/// `done <disk>` or `failed <disk> <error>`. If a disk can be chosen, all follow,
/// as `<disk> <sectors> <why not, or ok>`.
pub fn report() -> String {
    let system = match *SOURCE.lock() {
        Source::Bios => return "bios\n".into(),
        Source::Installed => return "installed\n".into(),
        Source::Unknown => return "unknown\n".into(),
        Source::Medium(system) => system,
    };
    let (phase, name) = PHASE.lock().clone();
    let mut out = match phase {
        Phase::Ready => "ready\n".into(),
        Phase::Writing(done, total) => return format!("writing {name} {done} {total}\n"),
        Phase::Done => format!("done {name}\n"),
        Phase::Failed(e) => format!("failed {name} {e:?}\n"),
    };
    for (name, device) in drivers::devices() {
        if let Device::Block(disk) = device {
            out += &format!("{name} {} {}\n", disk.sectors(), refusal(system, &*disk).map_or("ok", |r| r.0));
        }
    }
    out
}
