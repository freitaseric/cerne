//! Application packages: what `app.sh package` makes and the installer reads.
//!
//! ```text
//! "CERNEAP1", manifest length, program length (u32, little-endian)
//! manifest: lines of "key = value"
//! program: an ELF file
//! SHA-256 of everything before
//! ```
//! The checksum finds damage. It does not say who made the package.
#![no_std]
extern crate alloc;

pub mod iso;
mod sha256;

use alloc::{format, string::String, vec::Vec};
pub use sha256::sha256;

const MAGIC: &[u8; 8] = b"CERNEAP1";
const MAX_MANIFEST: usize = 4096;
/// The file system cannot hold larger files.
pub const MAX_PROGRAM: usize = 4 << 20;
pub const MAX_PACKAGE: usize = 16 + MAX_MANIFEST + MAX_PROGRAM + 32;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Manifest {
    /// Names files and directories: lower-case letters, digits and dashes
    pub id: String,
    pub name: String,
    pub version: String,
    pub summary: String,
}

impl Manifest {
    /// Read and check a manifest. Unknown keys are ignored.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut m = Self::default();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (key, value) = line.split_once('=').ok_or_else(|| format!("not \"key = value\": {line}"))?;
            let value = value.trim().into();
            match key.trim() {
                "id" => m.id = value,
                "name" => m.name = value,
                "version" => m.version = value,
                "summary" => m.summary = value,
                _ => {}
            }
        }
        // The id becomes part of a path, so be strict.
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if m.id.is_empty() || m.id.len() > 32 || !m.id.chars().all(valid) {
            return Err("id: up to 32 lower-case letters, digits and dashes, please".into());
        }
        for (key, value, limit) in [("name", &m.name, 32), ("version", &m.version, 16), ("summary", &m.summary, 200)] {
            if value.chars().count() > limit || value.chars().any(char::is_control) {
                return Err(format!("{key}: too long, or strange characters"));
            }
        }
        if m.name.is_empty() || m.version.is_empty() {
            return Err("name and version are required".into());
        }
        Ok(m)
    }
    pub fn to_text(&self) -> String {
        format!("id = {}\nname = {}\nversion = {}\nsummary = {}\n", self.id, self.name, self.version, self.summary)
    }
}

/// A package that has passed all checks
#[derive(Debug)]
pub struct Package<'a> {
    pub manifest: Manifest,
    pub program: &'a [u8],
}

pub fn build(manifest: &Manifest, program: &[u8]) -> Result<Vec<u8>, String> {
    let text = manifest.to_text();
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&(program.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(program);
    let sum = sha256(&out);
    out.extend_from_slice(&sum);
    parse(&out)?; // whatever the installer would refuse, refuse here
    Ok(out)
}

pub fn parse(data: &[u8]) -> Result<Package<'_>, String> {
    let bad = || String::from("This is not a Cerne package, or it is incomplete.");
    let head = data.get(..16).filter(|h| h.starts_with(MAGIC)).ok_or_else(bad)?;
    let n = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) as usize;
    let (manifest_len, program_len) = (n(8), n(12));
    if manifest_len > MAX_MANIFEST || program_len > MAX_PROGRAM {
        return Err("The application is too large.".into());
    }
    let end = 16 + manifest_len + program_len;
    if data.len() < end + 32 {
        return Err(bad());
    }
    if sha256(&data[..end]) != data[end..end + 32] {
        return Err("The package is damaged: its checksum is wrong.".into());
    }
    let text = core::str::from_utf8(&data[16..16 + manifest_len]).map_err(|_| bad())?;
    let program = &data[16 + manifest_len..end];
    // 64-bit little-endian ELF, executable, for x86_64
    if !program.starts_with(b"\x7fELF\x02\x01\x01") || program.get(16..20) != Some(&[2, 0, 62, 0]) {
        return Err("The package does not contain a program for Cerne.".into());
    }
    Ok(Package { manifest: Manifest::parse(text)?, program })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sample() -> (Manifest, Vec<u8>) {
        let mut program = vec![7; 5000];
        program[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        program[16..20].copy_from_slice(&[2, 0, 62, 0]);
        let m = Manifest { id: "my-app".into(), name: "Meu Aplicação".into(), version: "1.0".into(), summary: "x = y".into() };
        (m, program)
    }

    #[test]
    fn round_trip() {
        let (m, program) = sample();
        let data = build(&m, &program).unwrap();
        let p = parse(&data).unwrap();
        assert_eq!((p.manifest, p.program), (m, &program[..]));
    }
    #[test]
    fn any_damage_is_found() {
        let (m, program) = sample();
        let good = build(&m, &program).unwrap();
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x10;
            assert!(parse(&bad).is_err(), "byte {i}");
        }
        for len in 0..good.len() {
            assert!(parse(&good[..len]).is_err(), "length {len}");
        }
    }
    #[test]
    fn dangerous_ids_are_refused() {
        for id in ["", "..", "../bin", "a/b", "A", "a b", "ç", &"a".repeat(33)] {
            assert!(Manifest::parse(&format!("id = {id}\nname = n\nversion = 1")).is_err(), "{id}");
        }
    }
    #[test]
    fn iso_round_trip() {
        for len in [0, 1, 2047, 2048, 2049, 100_000] {
            let data: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            let disc = iso::build(&data);
            let read = |at: u64, buf: &mut [u8]| {
                let at = at as usize;
                let part = disc.get(at..at + buf.len()).ok_or("past the end")?;
                buf.copy_from_slice(part);
                Ok::<_, &str>(())
            };
            assert_eq!(iso::read_package(read, 200_000).unwrap().unwrap(), data);
        }
    }
    #[test]
    fn broken_discs_do_no_harm() {
        let disc = iso::build(&[1; 5000]);
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut d = disc.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let at = 32768 + (seed >> 8) as usize % (d.len() - 32768);
                d[at] = (seed >> 24) as u8;
            }
            let read = |at: u64, buf: &mut [u8]| {
                let part = usize::try_from(at).ok().and_then(|at| d.get(at..at.checked_add(buf.len())?)).ok_or(())?;
                buf.copy_from_slice(part);
                Ok::<_, ()>(())
            };
            let _ = iso::read_package(read, 200_000);
        }
    }
}
