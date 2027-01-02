//! Runs on the developer's computer: image <output> <loader> <kernel> <options> <program>...
//!
//! Writes the image of a disk that a PC with UEFI starts Cerne from.
use esp::{fat32::Volume, gpt, SECTOR};
use std::hash::{BuildHasher, RandomState};
use std::io::{Seek, SeekFrom, Write};
use std::{env, fs, path::Path, process::exit};

const FIRST: u64 = 2048; // sectors, 1 MiB
const SECTORS: u64 = 64 << 11;

fn random_id() -> gpt::Guid {
    let number = || RandomState::new().hash_one(0) as u128;
    gpt::random_id((number() << 64 | number()).to_le_bytes())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [out, loader, kernel, options, programs @ ..] = &args[..] else {
        return Err("usage: image <output> <loader> <kernel> <options> <program>...".into());
    };
    let read = |path: &String| fs::read(path).map_err(|e| format!("{path}: {e}"));
    let mut files = vec![
        (boot::LOADER.to_string(), read(loader)?),
        (boot::KERNEL.to_string(), read(kernel)?),
        (boot::OPTIONS.to_string(), options.clone().into_bytes()),
    ];
    for program in programs {
        let name = Path::new(program).file_name().unwrap_or_default().to_string_lossy();
        files.push((format!("{}/{name}", boot::PROGRAMS), read(program)?));
    }
    let files: Vec<(&str, &[u8])> = files.iter().map(|(path, data)| (path.as_str(), data.as_slice())).collect();
    let volume = Volume::new(SECTORS, &files)?;

    let partition =
        gpt::Partition { kind: gpt::EFI_SYSTEM, id: random_id(), name: "Cerne", first: FIRST, sectors: SECTORS };
    let sectors = FIRST + SECTORS + 2048;
    let table = gpt::table(sectors, random_id(), &[partition])?;

    let mut file = fs::File::create(out).map_err(|e| format!("{out}: {e}"))?;
    let mut write = |at: u64, data: &[u8]| {
        file.seek(SeekFrom::Start(at * SECTOR as u64))?;
        file.write_all(data)
    };
    volume
        .write(FIRST, &mut write)
        .and_then(|()| table.iter().try_for_each(|(at, data)| write(*at, data)))
        .map_err(|e| format!("{out}: {e}"))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        exit(1);
    }
}
