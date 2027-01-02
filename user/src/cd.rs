//! Discs in CD drives, for the drivers of the controllers they are connected to.
//! `packet` sends a command packet to the drive and fills the buffer with its
//! answer.
use crate::{Errno, Result};

/// CD blocks hold this many bytes.
pub const BLOCK: usize = 2048;
const SECTOR: usize = 512;
type Packet = [u8; 12];

/// After a change of disc, drives refuse a few commands until they have been
/// asked why.
fn insist(packet: &mut impl FnMut(Packet, &mut [u8]) -> Result<()>, command: Packet, out: &mut [u8]) -> Result<()> {
    for _ in 0..4 {
        if packet(command, out).is_ok() {
            return Ok(());
        }
        let _ = packet([3, 0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0], &mut [0; 18]);
    }
    Err(Errno::Io)
}

/// The size in sectors of 512 bytes. Fails without a disc.
pub fn sectors(mut packet: impl FnMut(Packet, &mut [u8]) -> Result<()>) -> Result<u64> {
    let mut r = [0; 8];
    insist(&mut packet, [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut r)?;
    let last = u32::from_be_bytes([r[0], r[1], r[2], r[3]]) as u64;
    if u32::from_be_bytes([r[4], r[5], r[6], r[7]]) != BLOCK as u32 {
        return Err(Errno::Io); // an audio disc
    }
    Ok((last + 1) * (BLOCK / SECTOR) as u64)
}

pub fn read(mut packet: impl FnMut(Packet, &mut [u8]) -> Result<()>, sector: u64, out: &mut [u8]) -> Result<()> {
    let start = sector.checked_mul(SECTOR as u64).ok_or(Errno::Invalid)?;
    let mut block = [0; BLOCK];
    let mut done = 0;
    while done < out.len() {
        let at = start + done as u64;
        let lba = u32::try_from(at / BLOCK as u64).map_err(|_| Errno::Invalid)?.to_be_bytes();
        insist(&mut packet, [0x28, 0, lba[0], lba[1], lba[2], lba[3], 0, 0, 1, 0, 0, 0], &mut block)?;
        let skip = (at % BLOCK as u64) as usize;
        let n = (BLOCK - skip).min(out.len() - done);
        out[done..done + n].copy_from_slice(&block[skip..skip + n]);
        done += n;
    }
    Ok(())
}
