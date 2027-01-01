//! Just enough of ISO 9660 to put one file on a CD image and find it again.
//! Any virtual machine can insert such an image.
use alloc::{vec, vec::Vec};

const BLOCK: usize = 2048;
const FILE: &[u8] = b"APP.PKG;1";
const VOLUME: usize = 16;
const ROOT: usize = 20;
const DATA: usize = 21;

fn both_16(v: u16) -> [u8; 4] {
    let (l, b) = (v.to_le_bytes(), v.to_be_bytes());
    [l[0], l[1], b[0], b[1]]
}
fn both_32(v: u32) -> [u8; 8] {
    let mut r = [0; 8];
    r[..4].copy_from_slice(&v.to_le_bytes());
    r[4..].copy_from_slice(&v.to_be_bytes());
    r
}
fn record(name: &[u8], block: usize, size: usize, directory: bool) -> Vec<u8> {
    let mut r = vec![0; (33 + name.len()).next_multiple_of(2)];
    r[0] = r.len() as u8;
    r[2..10].copy_from_slice(&both_32(block as u32));
    r[10..18].copy_from_slice(&both_32(size as u32));
    r[18..25].copy_from_slice(&[127, 1, 1, 0, 0, 0, 0]); // 2027-01-01
    r[25] = if directory { 2 } else { 0 };
    r[28..32].copy_from_slice(&both_16(1));
    r[32] = name.len() as u8;
    r[33..33 + name.len()].copy_from_slice(name);
    r
}

/// A CD image whose only file is the package.
pub fn build(package: &[u8]) -> Vec<u8> {
    let blocks = DATA + package.len().div_ceil(BLOCK);
    // Some drives read ahead and dislike a disc that ends right there.
    let blocks = blocks + 150;
    let mut out = vec![0; blocks * BLOCK];

    let v = &mut out[VOLUME * BLOCK..][..BLOCK];
    v[..7].copy_from_slice(b"\x01CD001\x01");
    v[8..72].fill(b' ');
    v[40..49].copy_from_slice(b"CERNE_APP");
    v[80..88].copy_from_slice(&both_32(blocks as u32));
    v[120..124].copy_from_slice(&both_16(1));
    v[124..128].copy_from_slice(&both_16(1));
    v[128..132].copy_from_slice(&both_16(BLOCK as u16));
    v[132..140].copy_from_slice(&both_32(10)); // size of the path tables
    v[140..144].copy_from_slice(&18u32.to_le_bytes());
    v[148..152].copy_from_slice(&19u32.to_be_bytes());
    v[156..190].copy_from_slice(&record(&[0], ROOT, BLOCK, true));
    v[190..813].fill(b' ');
    for at in [813, 830, 847, 864] {
        v[at..at + 16].fill(b'0');
    }
    v[881] = 1;
    out[(VOLUME + 1) * BLOCK..][..7].copy_from_slice(b"\xffCD001\x01");

    out[18 * BLOCK..][..10].copy_from_slice(&[1, 0, ROOT as u8, 0, 0, 0, 1, 0, 0, 0]);
    out[19 * BLOCK..][..10].copy_from_slice(&[1, 0, 0, 0, 0, ROOT as u8, 0, 1, 0, 0]);

    let mut at = ROOT * BLOCK;
    for r in [
        record(&[0], ROOT, BLOCK, true),
        record(&[1], ROOT, BLOCK, true),
        record(FILE, DATA, package.len(), false),
    ] {
        out[at..at + r.len()].copy_from_slice(&r);
        at += r.len();
    }
    out[DATA * BLOCK..][..package.len()].copy_from_slice(package);
    out
}

/// Look for a package on a disc. `read` fills its buffer from a byte position,
/// always in multiples of 2048. None: another kind of disc, or too large.
pub fn read_package<E>(
    mut read: impl FnMut(u64, &mut [u8]) -> Result<(), E>, limit: usize,
) -> Result<Option<Vec<u8>>, E> {
    let mut b = vec![0; BLOCK];
    read((VOLUME * BLOCK) as u64, &mut b)?;
    if b[..6] != *b"\x01CD001" {
        return Ok(None);
    }
    let n = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let (root, size) = (n(&b, 158), n(&b, 166));
    for i in 0..size.div_ceil(BLOCK).min(64) {
        read((root as u64 + i as u64) * BLOCK as u64, &mut b)?;
        let mut at = 0;
        // Records do not cross blocks; a length of 0 ends the block.
        while at + 33 <= BLOCK && b[at] as usize >= 34 && at + b[at] as usize <= BLOCK {
            let r = &b[at..at + b[at] as usize];
            if r.get(33..33 + r[32] as usize) == Some(FILE) {
                let (start, size) = (n(r, 2), n(r, 10));
                if size > limit {
                    return Ok(None);
                }
                let mut data = vec![0; size.next_multiple_of(BLOCK)];
                for (k, part) in data.chunks_mut(8 * BLOCK).enumerate() {
                    read((start as u64 + 8 * k as u64) * BLOCK as u64, part)?;
                }
                data.truncate(size);
                return Ok(Some(data));
            }
            at += r.len();
        }
    }
    Ok(None)
}
