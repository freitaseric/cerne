//! Runs the file system on a simulated disk, and cuts the power after every
//! single write.
use super::*;
use std::{cell::{Cell, RefCell}, collections::BTreeMap, collections::BTreeSet, rc::Rc};

enum Event {
    Write(usize, Vec<u8>),
    Flush,
}
/// A disk in memory that remembers what was done to it
#[derive(Clone, Default)]
struct Ram {
    data: Rc<RefCell<Vec<u8>>>,
    log: Rc<RefCell<Vec<Event>>>,
    /// The write or flush with this number fails.
    fail_at: Rc<Cell<Option<usize>>>,
}
impl Ram {
    fn new(data: Vec<u8>) -> Self {
        Self { data: Rc::new(RefCell::new(data)), ..Default::default() }
    }
    fn empty(blocks: usize) -> Self {
        let mut data = vec![0; blocks * BLOCK];
        data[..8].copy_from_slice(FORMAT_ME);
        Self::new(data)
    }
    fn done(&self, event: Event) -> Result<()> {
        self.log.borrow_mut().push(event);
        if self.fail_at.get() == Some(self.log.borrow().len()) { Err(Errno::Io) } else { Ok(()) }
    }
}
impl Disk for Ram {
    fn sectors(&self) -> u64 {
        (self.data.borrow().len() / SECTOR) as u64
    }
    fn read(&self, sector: u64, buf: &mut [u8]) -> Result<()> {
        buf.copy_from_slice(&self.data.borrow()[sector as usize * SECTOR..][..buf.len()]);
        Ok(())
    }
    fn write(&self, sector: u64, data: &[u8]) -> Result<()> {
        let at = sector as usize * SECTOR;
        self.data.borrow_mut()[at..at + data.len()].copy_from_slice(data);
        self.done(Event::Write(at, data.to_vec()))
    }
    fn flush(&self) -> Result<()> {
        self.done(Event::Flush)
    }
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }
}

const NOW: u64 = 1_800_000_000;
fn mount(disk: &Ram) -> Volume<Ram> {
    Volume::mount(disk.clone(), || NOW).expect("mounting")
}

/// Everything in a volume: paths with the contents of files, None for directories
type Tree = BTreeMap<String, Option<Rc<Vec<u8>>>>;

fn walk(v: &mut Volume<Ram>) -> Tree {
    let mut tree = Tree::new();
    let mut dirs = vec![(String::new(), ROOT)];
    while let Some((path, dir)) = dirs.pop() {
        for (name, ino) in v.list(dir).unwrap() {
            let path = format!("{path}/{name}");
            let info = v.info(ino).unwrap();
            let data = (!info.is_dir).then(|| {
                let mut data = vec![0; info.size as usize];
                assert_eq!(v.read(ino, 0, &mut data), Ok(data.len()));
                Rc::new(data)
            });
            if info.is_dir {
                dirs.push((path.clone(), ino));
            }
            assert!(tree.insert(path, data).is_none(), "a name appears twice");
        }
    }
    tree
}

/// Every block and inode is used once and marked so, or unused and free.
fn check(v: &mut Volume<Ram>, may_leak: bool) {
    let mut used: BTreeSet<u32> = (0..v.data).collect();
    let mut claim = |n: u32| n == 0 || used.insert(n);
    v.journal.iter().for_each(|&n| assert!(claim(n), "journal block {n} used twice"));
    let (mut inodes, mut next) = (BTreeSet::from([ROOT]), vec![ROOT]);
    while let Some(ino) = next.pop() {
        let mut inode = v.inode(ino).unwrap();
        for k in 0..inode.size.div_ceil(BLOCK as u32) as usize {
            let n = v.block_of(&mut inode, k, None).unwrap();
            assert!(claim(n), "block {n} used twice");
        }
        let top = inode.blocks[DIRECT];
        assert!(claim(top), "list {top} used twice");
        if top != 0 && inode.size > SHORT {
            let lists = *v.read_block(top).unwrap();
            (0..PER_BLOCK).for_each(|i| assert!(claim(get(&lists, i)), "list used twice"));
        }
        if inode.kind == DIR {
            for (_, child) in v.list(ino).unwrap() {
                assert!(inodes.insert(child), "inode {child} has two names");
                next.push(child);
            }
        }
    }
    for n in 0..v.blocks {
        let marked = v.is_used(n).unwrap();
        assert!(marked || !used.contains(&n), "block {n} is in use but marked free");
        assert!(may_leak || !marked || used.contains(&n), "block {n} is lost");
    }
    for n in 0..v.inodes {
        let kind = v.inode(n).unwrap().kind;
        assert!(kind != FREE || !inodes.contains(&n), "inode {n} is in use but free");
        assert!(may_leak || kind == FREE || inodes.contains(&n), "inode {n} is lost");
    }
    let free = (0..v.blocks).filter(|&n| !v.is_used(n).unwrap()).count();
    assert_eq!(v.space().1, (free * BLOCK) as u64);
}

#[derive(Clone, Debug)]
enum Op {
    Create(String),
    Mkdir(String),
    Write(String, usize, usize),
    Truncate(String),
    Unlink(String),
    Rename(String, String),
}
use Op::*;

/// Inode of a path's directory, and the name in it
fn parent<'a>(v: &mut Volume<Ram>, path: &'a str) -> Result<(u32, &'a str)> {
    let (dirs, name) = path.rsplit_once('/').unwrap();
    let dir = dirs.split('/').skip(1).try_fold(ROOT, |dir, name| v.find(dir, name))?;
    Ok((dir, name))
}
fn find(v: &mut Volume<Ram>, path: &str) -> Result<u32> {
    let (dir, name) = parent(v, path)?;
    v.find(dir, name)
}

fn find_file(v: &mut Volume<Ram>, path: &str) -> Result<u32> {
    let ino = find(v, path)?;
    if v.info(ino)?.is_dir { Err(Errno::IsDir) } else { Ok(ino) }
}

/// Do something to the volume and to the model of it.
fn apply(v: &mut Volume<Ram>, tree: &mut Tree, op: &Op, seed: usize) -> Result<()> {
    match op {
        Create(p) | Mkdir(p) => {
            let (dir, name) = parent(v, p)?;
            let is_dir = matches!(op, Mkdir(_));
            v.create(dir, name, is_dir)?;
            tree.insert(p.clone(), (!is_dir).then(Rc::default));
        }
        Write(p, at, len) => {
            let ino = find_file(v, p)?;
            let data: Vec<u8> = (0..*len).map(|i| (i * 7 + i / 512 + seed * 13) as u8 | 1).collect();
            let n = v.write(ino, *at as u64, &data)?;
            let file = Rc::make_mut(tree.get_mut(p).unwrap().as_mut().unwrap());
            file.resize(file.len().max(at + n), 0);
            file[*at..at + n].copy_from_slice(&data[..n]);
        }
        Truncate(p) => {
            let ino = find_file(v, p)?;
            v.truncate(ino)?;
            tree.insert(p.clone(), Some(Rc::default()));
        }
        Unlink(p) => {
            let (dir, name) = parent(v, p)?;
            v.unlink(dir, name)?;
            tree.remove(p);
        }
        Rename(from, to) => {
            let ((a, a_name), (b, b_name)) = (parent(v, from)?, parent(v, to)?);
            v.rename(a, a_name, b, b_name)?;
            let moved: Vec<String> =
                tree.keys().filter(|p| *p == from || p.starts_with(&format!("{from}/"))).cloned().collect();
            let moved: Vec<_> = moved.into_iter().map(|p| (format!("{to}{}", &p[from.len()..]), tree.remove(&p).unwrap())).collect();
            tree.extend(moved);
        }
    }
    Ok(())
}

/// Whether `found` is the state `is`. A file overwritten in place by the change
/// that leads to or from `other` may be a mixture.
fn same(found: &Tree, is: &Tree, other: &Tree) -> bool {
    found.len() == is.len()
        && found.iter().zip(is).all(|((p, a), (q, b))| {
            let c = other.get(p).cloned().flatten().unwrap_or_default();
            p == q
                && match (a, b) {
                    (None, None) => true,
                    (Some(a), Some(b)) => {
                        a == b || a.len() == b.len() && (0..a.len()).all(|i| a[i] == b[i] || c.get(i) == Some(&a[i]))
                    }
                    _ => false,
                }
        })
}

/// Call `f` with what may be on the disk if the power fails after each event:
/// (events that happened, contents). Writes since the last flush may have
/// reached the disk or not, each sector on its own.
fn cuts(mut durable: Vec<u8>, log: &[Event], random: &mut Random, mut f: impl FnMut(usize, Vec<u8>)) {
    let mut pending: Vec<(usize, &[u8])> = Vec::new();
    for n in 0..=log.len() {
        for mode in 0..if pending.is_empty() { 1 } else { 7 } {
            let mut image = durable.clone();
            let middle = random.below(pending.len().max(1));
            for (i, (at, sector)) in pending.iter().enumerate() {
                let arrived = match mode {
                    0 => true,
                    1 => i % 8 == 7, // only the end of each block
                    2 => i + 1 != pending.len(),
                    3 => random.below(8) != 0,
                    4 | 5 => i > middle, // the later ones first
                    _ => random.below(2) == 0,
                };
                if arrived {
                    image[*at..at + SECTOR].copy_from_slice(sector);
                }
            }
            f(n, image);
        }
        match log.get(n) {
            Some(Event::Write(at, data)) => {
                pending.extend(data.chunks(SECTOR).enumerate().map(|(i, s)| (at + i * SECTOR, s)))
            }
            Some(Event::Flush) => pending.drain(..).for_each(|(at, s)| durable[at..at + SECTOR].copy_from_slice(s)),
            None => {}
        }
    }
}

/// Run `ops` on a disk, then again with a power cut after each write, and then
/// with a second cut while the first one is being repaired.
fn survive(start: Vec<u8>, tree: Tree, ops: &[Op], may_leak: bool) -> usize {
    let disk = Ram::new(start.clone());
    let mut v = mount(&disk);
    let mut states = vec![tree.clone()];
    let mut ends = vec![0];
    let mut tree = tree;
    assert!(walk(&mut v) == tree);
    for (i, op) in ops.iter().enumerate() {
        let before = disk.log.borrow().len();
        if let Err(e) = apply(&mut v, &mut tree, op, i) {
            assert!(!matches!(e, Errno::Io | Errno::TooBig), "{op:?}: {e:?}");
        }
        check(&mut v, may_leak);
        assert!(walk(&mut v) == tree, "{op:?}");
        if disk.log.borrow().len() > before {
            states.push(tree.clone());
            ends.push(disk.log.borrow().len());
        }
    }
    let verify = |image: Vec<u8>, done: usize| {
        let disk = Ram::new(image);
        let mut v = mount(&disk);
        check(&mut v, may_leak);
        let found = walk(&mut v);
        let next = states.get(done + 1).unwrap_or(&states[done]);
        assert!(same(&found, &states[done], next) || same(&found, next, &states[done]), "neither before nor after change {done}");
        disk.log
    };
    let (mut random, mut again) = (Random(99), Random(7));
    let log = disk.log.borrow();
    cuts(start, &log, &mut random, |n, image| {
        // What was reported as done is there.
        let done = ends.iter().rposition(|&e| e <= n).unwrap();
        let repair = verify(image.clone(), done);
        if again.below(4) == 0 {
            let repair = repair.borrow();
            cuts(image, &repair, &mut Random(n as u64 + 1), |_, image| drop(verify(image, done)));
        }
    });
    log.len()
}

fn formatted(blocks: usize) -> Vec<u8> {
    let disk = Ram::empty(blocks);
    mount(&disk);
    disk.data.take()
}
fn s(text: &str) -> String {
    text.into()
}

#[test]
fn a_power_cut_at_any_write_is_harmless() {
    let mut ops = vec![Mkdir(s("/d")), Create(s("/d/save~")), Write(s("/d/save~"), 0, 5000), Create(s("/big"))];
    // Grow into the lists of blocks, and past their end
    ops.extend((0..3).map(|i| Write(s("/big"), i * MAX_WRITE, MAX_WRITE)));
    ops.extend([Write(s("/big"), 10_000, 9_000), Write(s("/big"), SHORT as usize - 5000, 9_000)]);
    // Safe saving
    for i in 0..6 {
        ops.extend([Rename(s("/d/save~"), s("/d/save")), Create(s("/d/save~")), Write(s("/d/save~"), 0, 3000 * i + 1)]);
    }
    ops.extend([Mkdir(s("/e")), Rename(s("/d"), s("/e/moved")), Rename(s("/big"), s("/e/moved/save"))]);
    ops.extend([Truncate(s("/e/moved/save")), Write(s("/e/moved/save"), 0, 20_000), Write(s("/e/moved/save"), 20_000, 100)]);
    ops.extend([Unlink(s("/e/moved/save")), Unlink(s("/e/moved/save~")), Unlink(s("/e/moved")), Unlink(s("/e"))]);
    let n = survive(formatted(256), Tree::new(), &ops, false);
    println!("{n} cut points");
    assert!(n > 100);
}

#[test]
fn random_changes_survive_power_cuts() {
    let mut total = 0;
    for seed in 1..=12 {
        let mut r = Random(seed * 0x9E37_79B9);
        let path = |r: &mut Random| {
            let dir = ["", "", "/x", "/y", "/x/y"][r.below(5)];
            format!("{dir}/{}", ["a", "b", "c", "x", "y"][r.below(5)])
        };
        let changes = (0..120).map(|_| match r.below(12) {
                0..=2 => Create(path(&mut r)),
                3 => Mkdir(path(&mut r)),
                4..=6 => Write(path(&mut r), r.below(3) * r.below(60_000), 1 + r.below(MAX_WRITE)),
                7 => Truncate(path(&mut r)),
                8 | 9 => Unlink(path(&mut r)),
                _ => {
                    let (from, to) = (path(&mut r), path(&mut r));
                    // The kernel refuses this one.
                    if to.starts_with(&format!("{from}/")) { Create(to) } else { Rename(from, to) }
                }
            });
        let ops: Vec<Op> = [Mkdir(s("/x")), Mkdir(s("/y"))].into_iter().chain(changes).collect();
        total += survive(formatted(200), Tree::new(), &ops, false);
    }
    println!("{total} cut points");
}

/// What the older version would have left on the disk: no journal, no times
fn downgrade(mut image: Vec<u8>) -> Vec<u8> {
    let disk = Ram::new(image.clone());
    let mut v = mount(&disk);
    v.checkpoint().unwrap();
    image.copy_from_slice(&disk.data.borrow());
    for &n in &v.journal {
        image[BLOCK + n as usize / 8] &= !(1 << (n % 8));
        image[n as usize * BLOCK..][..BLOCK].fill(0xAA);
    }
    image[..8].copy_from_slice(MAGIC_1);
    put(&mut image, 6, 0);
    for ino in 0..v.inodes as usize {
        let at = v.table as usize * BLOCK + ino * INODE;
        let kind = get(&image[at..], 0) & 3;
        put(&mut image[at..], 0, kind);
    }
    image
}

#[test]
fn older_disks_are_converted_safely() {
    let disk = Ram::new(formatted(256));
    let (mut v, mut tree) = (mount(&disk), Tree::new());
    let ops = [Mkdir(s("/d")), Create(s("/d/f")), Write(s("/d/f"), 0, MAX_WRITE), Write(s("/d/f"), MAX_WRITE, MAX_WRITE)];
    ops.iter().enumerate().for_each(|(i, op)| apply(&mut v, &mut tree, op, i).unwrap());
    let old = downgrade(disk.data.borrow().clone());
    let ino = find(&mut mount(&Ram::new(old.clone())), "/d/f").unwrap();
    assert_eq!(mount(&Ram::new(old.clone())).info(ino).unwrap().modified, 0);

    // `survive` starts counting before mounting, so this includes the conversion.
    let n = survive(old, tree, &[Create(s("/new")), Write(s("/new"), 0, 9000), Unlink(s("/d/f"))], false);
    println!("{n} cut points");
}

#[test]
fn a_full_older_disk_is_converted_once_there_is_room() {
    let disk = Ram::new(formatted(256));
    let (mut v, mut tree) = (mount(&disk), Tree::new());
    for name in ["/a", "/b", "/c"] {
        apply(&mut v, &mut tree, &Create(s(name)), 0).unwrap();
    }
    for i in 0..3 {
        apply(&mut v, &mut tree, &Write(s("/a"), i * MAX_WRITE, MAX_WRITE), i).unwrap();
        apply(&mut v, &mut tree, &Write(s("/b"), i * MAX_WRITE, MAX_WRITE), i).unwrap();
    }
    let mut old = downgrade(disk.data.borrow().clone());
    // Fill it up with space lost long ago.
    let mut left = 20;
    for n in (v.data as usize..256).rev() {
        let (byte, bit) = (BLOCK + n / 8, 1 << (n % 8));
        if old[byte] & bit == 0 && left > 0 {
            left -= 1;
        } else {
            old[byte] |= bit;
        }
    }
    let disk = Ram::new(old.clone());
    let mut v = mount(&disk);
    assert!(!v.has_journal() && walk(&mut v) == tree);
    assert_eq!(v.create(ROOT, "new", false).err(), Some(Errno::NoSpace));
    assert_eq!(v.rename(ROOT, "a", ROOT, "z"), Err(Errno::NoSpace));
    let ops = [Write(s("/a"), 100, 5000), Unlink(s("/b")), Truncate(s("/a")), Create(s("/new")), Rename(s("/c"), s("/new"))];
    ops.iter().enumerate().for_each(|(i, op)| {
        let (mut v, mut tree) = (mount(&disk), walk(&mut mount(&disk)));
        apply(&mut v, &mut tree, op, i).unwrap();
    });
    assert!(mount(&disk).has_journal());
    println!("{} cut points", survive(old, tree, &ops, true));
}

#[test]
fn errors_change_nothing() {
    let disk = Ram::new(formatted(200));
    let (mut v, mut tree) = (mount(&disk), Tree::new());
    for op in [Mkdir(s("/d")), Mkdir(s("/e")), Create(s("/d/f")), Create(s("/g"))] {
        apply(&mut v, &mut tree, &op, 0).unwrap();
    }
    let mut refused = |op, e| assert_eq!(apply(&mut v, &mut tree, &op, 0), Err(e), "{op:?}");
    refused(Create(s("/g")), Errno::Exists);
    refused(Unlink(s("/d")), Errno::NotEmpty);
    refused(Unlink(s("/no")), Errno::NotFound);
    refused(Rename(s("/no"), s("/g")), Errno::NotFound);
    refused(Rename(s("/g"), s("/d")), Errno::Exists);
    refused(Rename(s("/e"), s("/g")), Errno::Exists);
    refused(Rename(s("/e"), s("/d")), Errno::Exists);
    refused(Write(s("/g"), MAX_SIZE as usize, 1), Errno::TooBig);
    refused(Write(s("/g"), usize::MAX, 1), Errno::TooBig);
    refused(Create("/".to_string() + &"n".repeat(NAME_MAX + 1)), Errno::Invalid);

    // Fill the disk. What still fits is written, and deleting frees it all.
    let before = v.space().1;
    let mut at = 0;
    let error = loop {
        match apply(&mut v, &mut tree, &Write(s("/g"), at, 30_001), at) {
            Ok(()) => at = tree["/g"].as_ref().unwrap().len(),
            Err(e) => break e,
        }
    };
    assert_eq!((error, v.space().1), (Errno::NoSpace, 0));
    check(&mut v, false);
    assert!(walk(&mut mount(&disk)) == tree);
    let g = find(&mut v, "/g").unwrap();
    v.truncate(g).unwrap();
    assert_eq!(v.space().1, before);
    check(&mut v, false);
}

#[test]
fn a_failing_write_damages_nothing() {
    let ops = [Create(s("/a")), Write(s("/a"), 0, MAX_WRITE), Create(s("/b")), Write(s("/b"), 0, 9000), Rename(s("/b"), s("/a"))];
    let mut failures = 0;
    for old in [false, true] {
        let start = if old { downgrade(formatted(256)) } else { formatted(256) };
        for n in 1.. {
            let disk = Ram::new(start.clone());
            disk.fail_at.set(Some(n));
            let mut v = mount(&disk);
            // Enough rounds for the journal to start over
            for i in 0..8 * ops.len() {
                let mut ignored = walk(&mut v);
                let _ = apply(&mut v, &mut ignored, &ops[i % ops.len()], i);
            }
            let all_worked = disk.log.borrow().len() < n;
            // The last failed change may still turn up after a restart, unless
            // another one follows.
            disk.fail_at.set(None);
            v.create(ROOT, "last", false).unwrap();
            check(&mut v, false);
            let found = walk(&mut v);
            let mut again = mount(&disk);
            check(&mut again, false);
            assert!(walk(&mut again) == found, "failure of write {n}");
            if all_worked {
                break;
            }
            failures += 1;
        }
    }
    println!("{failures} failures");
}

#[test]
fn files_reach_four_gigabytes() {
    // Only parts of it are written, so that it fits.
    let mut v = mount(&Ram::new(formatted(2048)));
    let ino = v.create(ROOT, "f", false).unwrap();
    let places = [0, 52 << 10, SHORT as u64 - 3, 5 << 20, 1 << 30, (1 << 30) + (4 << 20) - 3, MAX_SIZE - 7];
    for at in places {
        assert_eq!(v.write(ino, at, &at.to_le_bytes()[..7]), Ok(7));
    }
    let info = v.info(ino).unwrap();
    assert_eq!((info.size, info.modified), (MAX_SIZE, NOW));
    let mut v = mount(&v.disk.clone());
    for at in places {
        let mut buf = [0; 7];
        assert_eq!(v.read(ino, at, &mut buf), Ok(7));
        assert_eq!(buf, at.to_le_bytes()[..7]);
    }
    let mut hole = [1; 100];
    assert_eq!(v.read(ino, 3 << 30, &mut hole), Ok(100));
    assert_eq!(hole, [0; 100]);
    check(&mut v, false);
    let before = v.space().1;
    v.unlink(ROOT, "f").unwrap();
    assert!(v.space().1 > before);
    check(&mut v, false);
}

#[test]
fn disks_with_something_else_are_left_alone() {
    let disk = Ram::new(vec![7; 1 << 20]);
    assert!(Volume::mount(disk.clone(), || 0).is_err_and(|e| e == Errno::NotFound));
    assert!(disk.log.borrow().is_empty());
}
