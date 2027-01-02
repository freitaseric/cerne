//! Application packages: what `app.sh package` makes and the installer reads.
//!
//! ```text
//! "CERNEAP2"
//! public key of the publisher (32 bytes)
//! lengths of manifest, license and program (u32, little-endian)
//! manifest: lines of "key = value"
//! license: text that the user has to accept, or empty
//! program: an ELF file
//! Ed25519 signature (64 bytes) of everything before, and nothing after it
//! ```
//! The signature proves that the owner of the key made the package as it is. It
//! does not say who that is: anyone can make a key and call themselves anything.
//! So the installer remembers the key, and only the same one can sign updates.
//!
//! **Changes.** A manifest can gain keys. Older systems ignore those they do not
//! know, unless the name ends in `!`: then they refuse the package. Any other
//! change needs a new number at the beginning, which older systems refuse.
//!
//! **Signing something else.** What is signed has to begin with eight bytes that
//! say what it is, as here, so that it can never pass for something else. If it
//! is large, sign a short text with its [`Sha512`], which reads it in pieces.
#![no_std]
extern crate alloc;

pub mod ed25519;
pub mod iso;
mod sha512;

use alloc::{format, string::String, vec::Vec};
pub use sha512::Sha512;

use ed25519::Key;

const MAGIC: &[u8; 8] = b"CERNEAP2";
/// Ending of package files
pub const EXTENSION: &str = ".cerne";
const LENGTHS: usize = 8 + 32;
const HEAD: usize = LENGTHS + 12;
const SIGNATURE: usize = 64;
const MAX_MANIFEST: usize = 4096;
const MAX_LICENSE: usize = 64 << 10;
/// The installer has all of it in memory.
pub const MAX_PROGRAM: usize = 4 << 20;
pub const MAX_PACKAGE: usize = HEAD + MAX_MANIFEST + MAX_LICENSE + MAX_PROGRAM + SIGNATURE;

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
    /// Read and check a manifest.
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
                key if key.ends_with('!') => return Err(format!("This needs a newer version of Cerne, which knows \"{key}\".")),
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
    /// Whoever has the secret part of this made the package. Nothing else in it
    /// says so reliably, not even the publisher's name.
    pub key: &'a Key,
    pub manifest: Manifest,
    pub license: &'a str,
    pub program: &'a [u8],
}

pub fn build(manifest: &Manifest, license: &str, program: &[u8], secret: &Key) -> Result<Vec<u8>, String> {
    let text = manifest.to_text();
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&ed25519::public_key(secret));
    for len in [text.len(), license.len(), program.len()] {
        out.extend_from_slice(&(len as u32).to_le_bytes());
    }
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(license.as_bytes());
    out.extend_from_slice(program);
    let signature = ed25519::sign(secret, &out);
    out.extend_from_slice(&signature);
    parse(&out)?; // whatever the installer would refuse, refuse here
    Ok(out)
}

/// Where the parts end, if the data has just the right length
fn parts(data: &[u8]) -> Result<[usize; 3], String> {
    let bad = || String::from("This is not a Cerne package, or it is incomplete.");
    let head = data.get(..HEAD).ok_or_else(bad)?;
    match &head[..8] {
        m if m == MAGIC => {}
        b"CERNEAP1" => return Err("This package is not signed, so nobody can tell who made it or whether it was changed. It was made for an older version of Cerne.".into()),
        m if m.starts_with(b"CERNEAP") => return Err("This package was made for a newer version of Cerne.".into()),
        _ => return Err(bad()),
    }
    let n = |i: usize| u32::from_le_bytes(head[LENGTHS + 4 * i..][..4].try_into().unwrap()) as usize;
    let (manifest, license, program) = (n(0), n(1), n(2));
    if manifest > MAX_MANIFEST || license > MAX_LICENSE || program > MAX_PROGRAM {
        return Err("The application is too large.".into());
    }
    let ends = [HEAD + manifest, HEAD + manifest + license, HEAD + manifest + license + program];
    if data.len() != ends[2] + SIGNATURE {
        return Err(bad());
    }
    Ok(ends)
}
fn take<'a>(data: &'a [u8], [manifest, license, program]: [usize; 3]) -> Result<Package<'a>, String> {
    let text = |part: &'a [u8]| core::str::from_utf8(part).map_err(|_| String::from("The package has invalid text."));
    Ok(Package {
        key: data[8..LENGTHS].try_into().unwrap(),
        manifest: Manifest::parse(text(&data[HEAD..manifest])?)?,
        license: text(&data[manifest..license])?,
        program: &data[license..program],
    })
}

/// Read and check a package. Nothing in it is looked at before its signature.
pub fn parse(data: &[u8]) -> Result<Package<'_>, String> {
    let ends = parts(data)?;
    let (signed, signature) = data.split_at(ends[2]);
    if !ed25519::verify(signed[8..LENGTHS].try_into().unwrap(), signed, signature.try_into().unwrap()) {
        return Err("This package is damaged, or somebody has changed it: its signature is wrong.".into());
    }
    let p = take(data, ends)?;
    // 64-bit little-endian ELF, executable, for x86_64
    if !p.program.starts_with(b"\x7fELF\x02\x01\x01") || p.program.get(16..20) != Some(&[2, 0, 62, 0]) {
        return Err("The package does not contain a program for Cerne.".into());
    }
    Ok(p)
}
/// For data that `parse` has accepted before: does not check the signature.
/// Panics if that is not true.
pub fn parse_unchecked(data: &[u8]) -> Package<'_> {
    parts(data).and_then(|ends| take(data, ends)).expect("checked before")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn bytes_from_hex(text: &str) -> Option<Vec<u8>> {
    let digits = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<Vec<_>>>()?;
    (digits.len() % 2 == 0).then(|| digits.chunks_exact(2).map(|d| d[0] << 4 | d[1]).collect())
}
/// The beginning of a key, for people to compare: "d75a 9801 82b1 0ab7 d54b".
/// Another key with the same one cannot be found by trying. Programs compare
/// whole keys.
pub fn fingerprint(key: &Key) -> String {
    key[..10].chunks(2).map(hex).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const SECRET: Key = [7; 32];

    fn sample() -> (Manifest, Vec<u8>) {
        let mut program = vec![7; 100];
        program[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        program[16..20].copy_from_slice(&[2, 0, 62, 0]);
        let m = Manifest { id: "my-app".into(), name: "Meu Aplicação".into(), version: "1.0".into(), publisher: "Eu & Cia".into(), summary: "x = y".into() };
        (m, program)
    }

    #[test]
    fn round_trip() {
        let (m, program) = sample();
        let data = build(&m, "Não há garantia.", &program, &SECRET).unwrap();
        let p = parse(&data).unwrap();
        assert_eq!((p.manifest, p.license, p.program), (m, "Não há garantia.", &program[..]));
        assert_eq!(p.key, &ed25519::public_key(&SECRET));
    }
    #[test]
    fn any_change_is_refused() {
        let (m, program) = sample();
        let good = build(&m, "Não há garantia.", &program, &SECRET).unwrap();
        for i in 0..good.len() {
            for change in [1, 0x10, 0xff] {
                let mut bad = good.clone();
                bad[i] ^= change;
                assert!(parse(&bad).is_err(), "byte {i}");
            }
        }
        for len in 0..good.len() {
            assert!(parse(&good[..len]).is_err(), "length {len}");
        }
        assert!(parse(&[&good[..], &[0]].concat()).is_err(), "something after the signature");
        // Another key cannot take over the signature, nor the contents without a new one.
        let other = build(&m, "Não há garantia.", &program, &[8; 32]).unwrap();
        for part in [8..LENGTHS, good.len() - SIGNATURE..good.len()] {
            let mut bad = good.clone();
            bad[part.clone()].copy_from_slice(&other[part]);
            assert!(parse(&bad).is_err());
        }
    }
    #[test]
    fn any_input_is_survived() {
        let (m, program) = sample();
        let good = build(&m, "x", &program, &SECRET).unwrap();
        let mut seed = 1u32;
        let mut random = move |below: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % below
        };
        let mut accepted = 0;
        for _ in 0..100_000 {
            let mut bad = good.clone();
            // Lengths that fit together, so that the parts are cut anywhere
            let lengths = [random(120), random(50), random(150)];
            for (i, len) in lengths.iter().enumerate() {
                bad[LENGTHS + 4 * i] = *len as u8;
            }
            bad.resize(HEAD + lengths.iter().sum::<usize>() + SIGNATURE, 0);
            // ...and most of the time, something else wrong anywhere
            for _ in 0..random(4) {
                let at = random(bad.len());
                bad[at] = random(256) as u8;
            }
            accepted += parts(&bad).and_then(|ends| take(&bad, ends)).is_ok() as u32;
            assert!(parts(&bad).is_err() || parts(&bad).unwrap()[2] + SIGNATURE == bad.len());
        }
        assert!(accepted > 1000, "{accepted}");
    }
    #[test]
    fn other_formats_are_named() {
        let (m, program) = sample();
        let mut data = build(&m, "", &program, &SECRET).unwrap();
        for (version, why) in [(b'1', "not signed"), (b'3', "newer version"), (b'x', "newer version")] {
            data[7] = version;
            assert!(parse(&data).unwrap_err().contains(why));
        }
    }
    #[test]
    fn unknown_keys_are_ignored_unless_marked() {
        let text = "id = x\nname = n\nversion = 1\n";
        assert!(Manifest::parse(&format!("{text}color = red")).is_ok());
        assert!(Manifest::parse(&format!("{text}sandbox! = yes")).unwrap_err().contains("newer version"));
    }
    #[test]
    fn hex_round_trip() {
        assert_eq!(bytes_from_hex("00fF10"), Some(vec![0, 255, 16]));
        for bad in ["0", "0g", "+1", "é"] {
            assert_eq!(bytes_from_hex(bad), None, "{bad}");
        }
        assert_eq!(fingerprint(&ed25519::public_key(&[0x9d; 32])).len(), 24);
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
