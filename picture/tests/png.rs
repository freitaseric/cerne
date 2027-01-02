//! Against files and a reader in Python (reference.py), and with damaged files
use picture::{decode, encode, Error, Limits, Picture};
use std::process::Command;

const LIMITS: Limits = Limits { side: 4096, memory: 16 << 20 };
const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/reference.py");

fn python(action: &str, path: &str) -> Vec<u8> {
    let out = Command::new("python3").args([SCRIPT, action, path]).output().expect("python3 runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}
fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks(4).map(|b| u32::from_be_bytes(b.try_into().unwrap())).collect()
}

/// Name, file, and what is in it
fn references(name: &str) -> Vec<(String, Vec<u8>, Picture)> {
    let path = format!("{}/{name}", env!("CARGO_TARGET_TMPDIR"));
    python("write", &path);
    let data = std::fs::read(path).unwrap();
    let (mut rest, mut parts) = (&data[..], Vec::new());
    while !rest.is_empty() {
        let (length, after) = rest.split_at(4);
        let (part, after) = after.split_at(words(length)[0] as usize);
        parts.push(part);
        rest = after;
    }
    let picture = |size: &[u8], pixels| Picture { w: words(size)[0] as i32, h: words(size)[1] as i32, pixels: words(pixels) };
    parts.chunks(4).map(|p| (String::from_utf8_lossy(p[0]).into(), p[2].to_vec(), picture(p[1], p[3]))).collect()
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) as usize % n
    }
}

#[test]
fn every_kind_of_file_is_read() {
    let all = references("kinds");
    assert!(all.len() > 200);
    for (name, file, picture) in all {
        assert!(decode(&file, &LIMITS).as_ref() == Ok(&picture), "{name}");
    }
}

/// What windows look like, and what compresses badly
fn samples() -> Vec<Picture> {
    let mut random = Random(99);
    let mut make = |w: i32, h: i32, f: &mut dyn FnMut(&mut Random, i32, i32) -> u32| {
        let pixels = (0..w * h).map(|i| f(&mut random, i % w, i / w)).collect();
        Picture { w, h, pixels }
    };
    vec![
        make(1, 1, &mut |_, _, _| 0x12345678),
        make(300, 200, &mut |_, x, y| if (x / 40 + y / 30) % 2 == 0 { 0xFFF7F5F0 } else { 0xFF1F6F5C }),
        make(257, 130, &mut |_, x, y| 0xFF000000 | (x as u32) << 15 & 0xFF0000 | (y as u32) << 8 | 0x40),
        make(190, 170, &mut |r, _, _| r.below(1 << 32) as u32),
        make(500, 90, &mut |r, x, _| if x % 7 == 0 { r.below(1 << 32) as u32 } else { 0x80FFFFFF }),
    ]
}

#[test]
fn what_is_written_can_be_read_by_others() {
    for (i, picture) in samples().into_iter().enumerate() {
        let (w, h) = (picture.w, picture.h);
        let opaque = Picture { pixels: picture.pixels.iter().map(|p| p | 0xFF000000).collect(), ..picture };
        for (alpha, should) in [(true, &picture), (false, &opaque)] {
            let file = encode(w, h, &picture.pixels, alpha);
            assert!(decode(&file, &LIMITS).as_ref() == Ok(should), "sample {i}");
            let path = format!("{}/written-{i}-{alpha}.png", env!("CARGO_TARGET_TMPDIR"));
            std::fs::write(&path, &file).unwrap();
            let read = words(&python("read", &path));
            assert!(read[..2] == [w as u32, h as u32] && read[2..] == should.pixels, "sample {i}");
        }
    }
    // Large areas in one color nearly disappear.
    let window = &samples()[1];
    assert!(encode(window.w, window.h, &window.pixels, false).len() < 300 * 200 * 3 / 50);
}

/// The checksum of the changed chunk is made right again half of the time, so
/// that what is behind it is tested, too.
#[test]
fn damaged_files_are_errors() {
    let files: Vec<_> = references("damaged").into_iter().filter(|f| f.1.len() < 2000).collect();
    let mut random = Random(7);
    let limits = Limits { side: 300, memory: 1 << 20 };
    let (mut errors, mut pictures) = (0, 0);
    for round in 0..300_000 {
        let mut file = files[random.below(files.len())].1.clone();
        for _ in 0..1 + random.below(3) {
            let at = random.below(file.len());
            match random.below(8) {
                0 => file.truncate(at.max(1)),
                1 => _ = file.remove(at),
                2 => file.insert(at, random.below(256) as u8),
                3 => file[at] = [0, 255, 127, 128][random.below(4)],
                _ => file[at] ^= 1 << random.below(8),
            }
            if file.len() < 2 {
                break;
            }
        }
        if round % 2 == 0 {
            repair(&mut file);
        }
        match decode(&file, &limits) {
            Ok(p) => {
                assert!(p.w <= 300 && p.h <= 300 && p.pixels.len() == (p.w * p.h) as usize);
                pictures += 1;
            }
            Err(_) => errors += 1,
        }
    }
    assert!(errors > 100_000 && pictures > 1000, "{errors} errors, {pictures} pictures");
}
fn repair(file: &mut [u8]) {
    let mut at = 8;
    while at + 12 <= file.len() {
        let length = words(&file[at..at + 4])[0] as usize;
        let end = at + 8 + length;
        if end + 4 > file.len() {
            return;
        }
        let sum = !file[at + 4..end].iter().fold(!0u32, |c, b| {
            (0..8).fold(c ^ *b as u32, |c, _| if c & 1 != 0 { 0xEDB88320 ^ c >> 1 } else { c >> 1 })
        });
        file[end..end + 4].copy_from_slice(&sum.to_be_bytes());
        at = end + 4;
    }
}

#[test]
fn limits_come_before_memory() {
    let mut file = encode(200, 100, &[0; 20_000], true);
    let fits = |side, memory| decode(&file, &Limits { side, memory }).map(|p| p.w);
    assert_eq!(fits(200, 1 << 20), Ok(200));
    assert_eq!(fits(199, 1 << 20), Err(Error::TooLarge));
    assert_eq!(fits(200, 100_000), Err(Error::TooLarge));
    assert_eq!(decode(b"GIF89a", &LIMITS), Err(Error::NotPng));
    assert_eq!(decode(&file[..file.len() - 12], &LIMITS), Err(Error::Damaged));
    // As large as the format allows: nothing may overflow.
    file[16..24].copy_from_slice(&[0x7F, 255, 255, 255, 0x7F, 255, 255, 255]);
    repair(&mut file);
    assert_eq!(decode(&file, &Limits { side: u32::MAX, memory: 1 << 30 }), Err(Error::TooLarge));
}

#[test]
fn other_sizes_keep_the_colors() {
    let picture = Picture { w: 4, h: 2, pixels: vec![0xFF0000FF, 0xFF0000FF, 0, 0, 0xFF0000FF, 0xFF0000FF, 0, 0] };
    assert_eq!(picture.scaled(2, 1).pixels, [0xFF0000FF, 0]);
    // What is transparent has no color that could show at an edge.
    assert_eq!(picture.scaled(1, 1).pixels, [0x7F0000FF]);
    assert_eq!(picture.scaled(8, 2).pixels[..8], [[0xFF0000FF; 4], [0; 4]].concat());
}
