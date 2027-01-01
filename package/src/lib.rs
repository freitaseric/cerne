//! Application packages: what `app.sh package` makes and the installer reads.
//!
//! ```text
//! "CERNEAP1", lengths of manifest, license and program (u32, little-endian)
//! manifest: lines of "key = value"
//! license: text that the user has to accept, or empty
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
/// Ending of package files
pub const EXTENSION: &str = ".cerne";
const HEAD: usize = 20;
const MAX_MANIFEST: usize = 4096;
const MAX_LICENSE: usize = 64 << 10;
/// The file system cannot hold larger files.
pub const MAX_PROGRAM: usize = 4 << 20;
pub const MAX_PACKAGE: usize = HEAD + MAX_MANIFEST + MAX_LICENSE + MAX_PROGRAM + 32;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Manifest {
    /// Names files and directories: lower-case letters, digits and dashes
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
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
                "publisher" => m.publisher = value,
                "summary" => m.summary = value,
                _ => {}
            }
        }
        // The id becomes part of a path, so be strict.
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if m.id.is_empty() || m.id.len() > 32 || !m.id.chars().all(valid) {
            return Err("id: up to 32 lower-case letters, digits and dashes, please".into());
        }
        for (key, value, limit) in [("name", &m.name, 32), ("version", &m.version, 16), ("publisher", &m.publisher, 48), ("summary", &m.summary, 200)] {
            if value.chars().count() > limit || value.chars().any(char::is_control) {
                return Err(format!("{key}: too long, or strange characters"));
            }
        }
        if m.name.is_empty() || m.version.is_empty() {
            return Err("name and version are required".into());
        }
        Ok(m)
    }
    /// What a package with this manifest is called, such as "tarefas-1.0.0.cerne"
    pub fn file_name(&self) -> String {
        let plain = |c: char| if c.is_ascii_alphanumeric() || c == '.' { c } else { '-' };
        format!("{}-{}{EXTENSION}", self.id, self.version.chars().map(plain).collect::<String>())
    }
    /// Is this version newer than `other`? Compares numbers as numbers: 1.10 is
    /// newer than 1.9.
    pub fn is_newer_than(&self, other: &Self) -> bool {
        let parts = |v: &str| v.split(['.', '-']).map(|p| (p.parse::<u64>().unwrap_or(0), String::from(p))).collect::<Vec<_>>();
        parts(&self.version) > parts(&other.version)
    }
    pub fn to_text(&self) -> String {
        let Self { id, name, version, publisher, summary } = self;
        format!("id = {id}\nname = {name}\nversion = {version}\npublisher = {publisher}\nsummary = {summary}\n")
    }
}

/// A package that has passed all checks
#[derive(Debug)]
pub struct Package<'a> {
    pub manifest: Manifest,
    pub license: &'a str,
    pub program: &'a [u8],
}

pub fn build(manifest: &Manifest, license: &str, program: &[u8]) -> Result<Vec<u8>, String> {
    let text = manifest.to_text();
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    for len in [text.len(), license.len(), program.len()] {
        out.extend_from_slice(&(len as u32).to_le_bytes());
    }
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(license.as_bytes());
    out.extend_from_slice(program);
    let sum = sha256(&out);
    out.extend_from_slice(&sum);
    parse(&out)?; // whatever the installer would refuse, refuse here
    Ok(out)
}

/// The lengths of the parts, if the data is complete
fn parts(data: &[u8]) -> Result<[usize; 3], String> {
    let bad = || String::from("This is not a Cerne package, or it is incomplete.");
    let head = data.get(..HEAD).filter(|h| h.starts_with(MAGIC)).ok_or_else(bad)?;
    let n = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) as usize;
    let (manifest, license, program) = (n(8), n(12), n(16));
    if manifest > MAX_MANIFEST || license > MAX_LICENSE || program > MAX_PROGRAM {
        return Err("The application is too large.".into());
    }
    let ends = [HEAD + manifest, HEAD + manifest + license, HEAD + manifest + license + program];
    if data.len() < ends[2] + 32 {
        return Err(bad());
    }
    Ok(ends)
}
fn take<'a>(data: &'a [u8], [manifest, license, program]: [usize; 3]) -> Result<Package<'a>, String> {
    let text = |part: &'a [u8]| core::str::from_utf8(part).map_err(|_| String::from("The package has invalid text."));
    Ok(Package {
        manifest: Manifest::parse(text(&data[HEAD..manifest])?)?,
        license: text(&data[manifest..license])?,
        program: &data[license..program],
    })
}

pub fn parse(data: &[u8]) -> Result<Package<'_>, String> {
    let ends = parts(data)?;
    if sha256(&data[..ends[2]]) != data[ends[2]..ends[2] + 32] {
        return Err("The package is damaged: its checksum is wrong.".into());
    }
    let p = take(data, ends)?;
    // 64-bit little-endian ELF, executable, for x86_64
    if !p.program.starts_with(b"\x7fELF\x02\x01\x01") || p.program.get(16..20) != Some(&[2, 0, 62, 0]) {
        return Err("The package does not contain a program for Cerne.".into());
    }
    Ok(p)
}
/// For data that `parse` has accepted before: skips the slow checksum.
/// Panics if that is not true.
pub fn parse_unchecked(data: &[u8]) -> Package<'_> {
    parts(data).and_then(|ends| take(data, ends)).expect("checked before")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sample() -> (Manifest, Vec<u8>) {
        let mut program = vec![7; 5000];
        program[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        program[16..20].copy_from_slice(&[2, 0, 62, 0]);
        let m = Manifest { id: "my-app".into(), name: "Meu Aplicação".into(), version: "1.0".into(), publisher: "Eu & Cia".into(), summary: "x = y".into() };
        (m, program)
    }

    #[test]
    fn round_trip() {
        let (m, program) = sample();
        let data = build(&m, "Não há garantia.", &program).unwrap();
        let p = parse(&data).unwrap();
        assert_eq!((p.manifest, p.license, p.program), (m, "Não há garantia.", &program[..]));
    }
    #[test]
    fn any_damage_is_found() {
        let (m, program) = sample();
        let good = build(&m, "Não há garantia.", &program).unwrap();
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
    fn versions_are_compared_as_numbers() {
        let m = |v: &str| Manifest { id: "x".into(), version: v.into(), ..Default::default() };
        for (new, old) in [("1.10", "1.9"), ("2", "1.9.9"), ("1.0.1", "1.0"), ("10.0", "9.0")] {
            assert!(m(new).is_newer_than(&m(old)) && !m(old).is_newer_than(&m(new)), "{new} {old}");
        }
        assert!(!m("1.0").is_newer_than(&m("1.0")));
        assert_eq!(m("1.0 beta/2").file_name(), "x-1.0-beta-2.cerne");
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
