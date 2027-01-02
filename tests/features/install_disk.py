"""Installs the system on disks with the wizard and without it, starts it from
there, and cuts the power in between. What is on the disks is checked by readers
of their own for GPT and FAT32. Run through ./run.sh test install_disk."""
import hashlib, mmap, os, random, re, struct, subprocess, sys, time, uuid, zlib
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

MIB = 1 << 20
EFI = uuid.UUID("C12A7328-F81F-11D2-BA4B-00A0C93EC93B")
CERNE = uuid.UUID("860C5FE6-E3A4-458A-8254-3F0911A8A376")
MEDIUM, SHELL, FIRST, USED, BAD, SMALL, LOG = (
    f"build/setup-{n}.img" for n in ("medium", "shell", "first", "used", "bad", "small", "log"))


# --- Reading disks

class Disk:
    def __init__(self, path):
        with open(path, "rb") as f:
            self.data = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
        self.sectors = len(self.data) // 512

    def read(self, sector, count=1):
        return self.data[sector * 512:(sector + count) * 512]


def table(read, sectors, here):
    """The partitions of the table with this header, as (type, first, count), or None"""
    h = read(here)
    size, sum = struct.unpack_from("<II", h, 12)
    if h[:8] != b"EFI PART" or size != 92 or zlib.crc32(h[:16] + bytes(4) + h[20:92]) != sum:
        return None
    this, other, first, last, disk, entries, count, length, sum = struct.unpack_from("<QQQQ16sQIII", h, 24)
    data = read(entries, count * length // 512)
    if zlib.crc32(data) != sum:
        return None
    assert (this, other) == (here, sectors - 1 if here == 1 else 1), "the headers know each other"
    assert (count, length, entries) == (128, 128, 2 if here == 1 else sectors - 33)
    assert (first, last) == (34, sectors - 34)
    parts = []
    for i in range(count):
        kind, id, start, end = struct.unpack_from("<16s16sQQ", data, i * length)
        if kind != bytes(16):
            assert first <= start <= end <= last and id != bytes(16)
            assert all(start >= p[1] + p[2] for p in parts), "partitions overlap"
            parts.append((uuid.UUID(bytes_le=kind), start, end - start + 1))
    return parts


def files(disk, start):
    """All files of the FAT32 file system at this sector: {path: contents}"""
    b = disk.read(start)
    sector, cluster, reserved, fats = struct.unpack_from("<HBHB", b, 11)
    hidden, total, size = struct.unpack_from("<III", b, 28)
    root, info, copy = struct.unpack_from("<IHH", b, 44)
    assert b[510:] == b"\x55\xaa" and (sector, fats, hidden) == (512, 2, start) and disk.read(start + copy) == b
    clusters = (total - reserved - 2 * size) // cluster
    assert 65525 <= clusters <= size * 128 - 2, "not FAT32"
    fat = disk.read(start + reserved, size)
    assert fat == disk.read(start + reserved + size, size), "the copies of the table differ"
    fat = struct.unpack(f"<{size * 128}I", fat)
    free, _ = struct.unpack_from("<II", disk.read(start + info), 488)
    assert free == fat[2:clusters + 2].count(0)
    seen = set()

    def chain(c):
        out = []
        while c < 0x0FFFFFF8:
            assert 2 <= c < clusters + 2 and c not in seen, "a damaged chain"
            seen.add(c)
            out.append(disk.read(start + reserved + 2 * size + (c - 2) * cluster, cluster))
            c = fat[c]
        return b"".join(out)

    def walk(c, path):
        long, found = "", {}
        for e in struct.iter_unpack("32s", chain(c)):
            e = e[0]
            if e[0] == 0:
                break
            if e[11] == 0x0F:
                long = (e[1:11] + e[14:26] + e[28:32]).decode("utf-16-le") + long
                continue
            name = long.split("\0")[0] or ".".join(filter(None, (e[:8].decode().strip(), e[8:11].decode().strip())))
            long = ""
            if e[0] == ord("."):
                continue
            high, low, length = struct.unpack_from("<H4xHI", e, 20)
            if e[11] & 0x10:
                found |= walk(high << 16 | low, f"{path}{name}/")
            else:
                found[path + name] = chain(high << 16 | low)[:length]
        return found
    found = walk(root, "")
    assert len(seen) == clusters - free, "clusters that belong to no file"
    return found


def check_installed(path, medium):
    """The disk has to have everything that is on the medium."""
    disk = Disk(path)
    parts = table(disk.read, disk.sectors, 1)
    assert parts and parts == table(disk.read, disk.sectors, disk.sectors - 1), "the two partition tables"
    (kind, start, count), (data_kind, data, data_count) = parts
    assert (kind, data_kind) == (EFI, CERNE) and count >= 2 * 100 * 2048 and start % 2048 == data % 2048 == 0
    mbr = disk.read(0)
    assert mbr[510:] == b"\x55\xaa" and mbr[446 + 16:510] == bytes(48)
    assert (mbr[450], *struct.unpack_from("<II", mbr, 454)) == (0xEE, 1, disk.sectors - 1)
    want = files(Disk(medium), 2048)
    want.pop("NvVars", None)  # see `contents`
    want["cerne/options.txt"] = want["cerne/options.txt"].replace(b"medium ", b"")
    found = files(disk, start)
    found.pop("NvVars", None)  # the disk may have been there while another one was started
    assert found.keys() == want.keys() and "EFI/BOOT/BOOTX64.EFI" in found and "cerne/bin/desktop" in found
    assert found == want and b"medium" not in found["cerne/options.txt"]
    assert disk.read(data)[:8] == b"CERNEFS2"
    assert struct.unpack_from("<I", disk.read(data), 8)[0] * 8 <= data_count


def check_nothing_starts(path, whole=True):
    """Without the first sector, neither firmware nor kernel look for a table. If
    whole, both tables have to be gone as well."""
    disk = Disk(path)
    assert disk.read(0) == bytes(512)
    assert not whole or disk.read(1)[:8] == disk.read(disk.sectors - 1)[:8] == bytes(8)


def contents(path):
    """Something that differs if any byte of the disk does. But QEMU's firmware
    keeps its settings in the file NvVars, on any FAT partition that it can write
    to. So in there, all other files are compared instead."""
    disk = Disk(path)
    system = next((p for p in table(disk.read, disk.sectors, 1) or [] if p[0] == EFI), None)
    if not system:
        return hashlib.sha256(disk.data).digest()
    _, start, count = system
    others = {name: data for name, data in files(disk, start).items() if name != "NvVars"}
    rest = disk.data[:start * 512], disk.data[(start + count) * 512:]
    return others, *(hashlib.sha256(part).digest() for part in rest)


def check_power_cuts(log, sectors, old):
    """Go through all writes of an installation over an installed system. At any
    point, what is on the disk is what was written before the last flush and any
    part of what came later. Wherever a partition table could be believed, all of
    the old system has to be there, or all of the new one.
    `old` has the sectors at both ends, where the tables are."""
    magic, version, count, size = struct.unpack_from("<QQQI", log, 0)
    assert (magic, version, size) == (0x6A736677736872, 1, 512)
    entries, at = [], 512
    for _ in range(count):
        sector, n, flags = struct.unpack_from("<QQQ", log, at)
        assert not n or not flags & 4, "nothing is discarded"
        entries.append((sector, n, flags, at + 512))
        at += 512 + n * 512
    # Before the kernel starts, the firmware writes its settings; see `contents`.
    entries = entries[next(i for i, e in enumerate(entries) if e[:2] != (0, 0) and e[0] == 0):]
    parts = table(lambda s, count=1: b"".join(old[s + i] for i in range(count)), sectors, 1)
    first, end = parts[0][1], parts[-1][1] + parts[-1][2]
    inside = lambda sector, n: max(0, min(sector + n, end) - max(sector, first))
    total = sum(inside(sector, n) for sector, n, _, _ in entries)
    durable, now = dict(old), dict(old)
    written = pending = believed = 0
    tables = False  # written to since the last flush
    for i, (sector, n, flags, data) in enumerate(entries):
        if flags & 1:  # a flush, before the data if there is any
            durable, written, pending, tables = dict(now), written + pending, 0, False
        for s in range(sector, sector + n):
            if s in now:
                now[s] = log[data + (s - sector) * 512:data + (s - sector + 1) * 512]
                tables = True
        pending += inside(sector, n)
        assert not (tables and pending), f"write {i}: a table and files without a flush between them"
        for state in durable, now:
            read = lambda s, count=1: b"".join(state[s + i] for i in range(count))
            if table(read, sectors, 1) or table(read, sectors, sectors - 1):
                believed += 1
                assert pending == 0 and written in (0, total), f"write {i}: a table, but {written} + {pending} of {total}"
    assert len(entries) > 100 and believed >= 4 and written == total > 8000, (len(entries), believed, written, total)
    return len(entries)


# --- Machines

def drive(path, id, *more):
    return "-drive", ",".join([f"if=none,id={id},format=raw,file={path}", *more])


def medium(path):
    """Started from first, and not visible to the system, as a USB stick"""
    return (*drive(path, "medium", "readonly=on"), "-device", "virtio-blk-pci,drive=medium,bootindex=0", "-nic", "none")


def nvme(path, *more):
    return *drive(path, "target", *more), "-device", "nvme,drive=target,serial=1"


def run(command, expect="\r\n> ", seconds=20):
    """Type a command for the shell. Returns what it printed."""
    start = len(m.log)
    m.serial(command + "\r")
    m.wait_for(command + "\r\n", seconds, start)
    start = m.log.index((command + "\r\n").encode(), start) + len(command)
    m.wait_for(expect, seconds, start)
    return m.log[start:].decode(errors="replace")


def start_shell(disk, options, *args):
    machine = Machine(disk, options, *args)
    machine.wait_for("\r\n> ", 120)
    return machine


def progress():
    """What the kernel says: a word, and how much is done in percent"""
    words = re.search(r"\n(\w+)([^\r]*)\r\n", run("cat /sys/install")).group(0).split()
    return words[0], int(words[2]) * 100 // int(words[3]) if words[0] == "writing" else 0


def quit():
    m.command("quit")
    m.end()


def open_wizard(title="Install Cerne"):
    m.press("Applications")
    return m.start("Install Cerne", title)


def choose(disk):
    """From the list of disks to the question"""
    all = re.findall(rb"(disk\d+): (\d+) MiB", m.log)
    can = [name.decode() for name, size in all if int(size) > 322]
    i = can.index(disk)
    m.type("\t" * (i + 1) + " " + "\t" * (len(can) - 1 - i + 3) + " ")
    m.top(f"Erase {disk}?")


def image(path, mib, *parts):
    with open(path, "wb") as f:
        for at, data in parts:
            f.seek(at)
            f.write(data)
        f.truncate(mib * MIB)


for path, options in (MEDIUM, "medium trace"), (SHELL, "medium init=/bin/sh"):
    subprocess.run(["./run.sh", "_image", path, options], check=True)
image(FIRST, 340)
image(USED, 350, (446, bytes([0, 0, 2, 0, 0x83, 0, 0, 0]) + struct.pack("<II", 2048, 600_000)), (510, b"\x55\xaa"),
      (MIB, random.Random(1).randbytes(30 * MIB)))
image(BAD, 330)
image(SMALL, 321)
disks = MEDIUM, FIRST, USED, BAD, SMALL
before = {path: contents(path) for path in disks}

# The medium on a controller that the system can see, and four other disks
m = Machine(FIRST, None, *nvme(USED), "-nic", "none",
            "-drive", f"if=none,id=bad,driver=raw,file.driver=blkdebug,file.image.driver=file,file.image.filename={BAD},"
            "file.inject-error.0.event=write_aio,file.inject-error.0.sector=9000", "-device", "nvme,drive=bad,serial=2",
            "-device", "ich9-ahci,id=sata", *drive(MEDIUM, "medium"), "-device", "ide-hd,drive=medium,bus=sata.0,bootindex=0",
            *drive(SMALL, "small"), "-device", "ide-hd,drive=small,bus=sata.1")
try:
    m.wait_for("desktop: ", 120)
    names = {int(size): name.decode() for name, size in re.findall(rb"(disk\d+): (\d+) MiB", m.log)}
    assert len(names) == 5
    first, used, bad = names[340], names[350], names[330]

    def cancelled(where):
        m.until(lambda: m.windows() == [], f"cancelling {where}")
        assert {path: contents(path) for path in disks} == before, f"a disk has changed: {where}"
    open_wizard()
    m.type("\t ")
    cancelled("at the start")
    open_wizard()
    m.type("\t\t ")
    m.top("Choose a disk")
    time.sleep(0.3)
    m.screen("build/install_disk.ppm")
    m.type("\t\t\t\t\t\t\t ")  # past three disks, Cancel and Back to Next, which is disabled, and around
    m.top("Choose a disk")
    m.key("alt", "f4")
    cancelled("in the list")
    open_wizard()
    m.type("\t\t ")
    m.top("Choose a disk")
    choose(used)
    m.type(first + "\n\t\t\t ")  # the name of another disk: only Cancel and Back are there
    time.sleep(0.3)
    assert m.windows()[-1].title == f"Erase {used}?"
    m.close_all()
    cancelled("after typing the wrong name")
    open_wizard()
    m.type("\t\t ")
    m.top("Choose a disk")
    choose(used)
    m.type(used + "\t ")
    cancelled("after typing the right name")
    print("ok  cancelling at each step leaves every disk as it was")

    open_wizard()
    m.type("\t\t ")
    m.top("Choose a disk")
    choose(bad)
    m.type(bad + "\t\t\t ")
    m.top("The installation failed", 60)
    m.type("\t\t ")  # Try again
    m.top("Choose a disk")
    check_nothing_starts(BAD)
    print("ok  a disk with errors is reported, and cannot be started")
    for disk, path in (used, USED), (first, FIRST):
        choose(disk)
        m.type(disk + "\t\t\t ")
        m.top("Cerne is installed", 60)
        check_installed(path, MEDIUM)
        if disk != first:
            m.type("\t ")
            m.until(lambda: m.windows() == [], "closing the wizard")
            open_wizard()
            m.type("\t\t ")
            m.top("Choose a disk")
    m.type("\t\t ")  # Restart, which ends QEMU here
    assert m.end(60) == 0, "restarting"
    assert contents(MEDIUM) == before[MEDIUM] and contents(SMALL) == before[SMALL]
    print("ok  installed on a used disk and on an empty one")

    # Without the medium
    m = Machine(FIRST, None, "-nic", "none")
    m.wait_for("disk0 mounted on /disk", 120)
    m.start("Terminal")
    m.type("write /disk/a.txt instalado\nexit\n")
    m.until(lambda: m.windows() == [], "the shell has written the file and ends", 60)
    open_wizard("Cerne cannot be installed now")
    m.close_all()
    m.shut_down()
    print("ok  the installed system starts, and has a place for files")
    # It uses its own disk, even if the kernel finds another one first.
    m = Machine(FIRST, None, *drive(USED, "target"), "-device", "nvme,drive=target,serial=1,bootindex=0", "-nic", "none")
    m.wait_for("disk1 mounted on /disk", 120)
    quit()
    # Without our loader, nobody says which disk it was: the first one.
    m = start_shell(FIRST, "init=/bin/sh")
    assert b"disk0 mounted on /disk" in m.log
    assert "instalado" in run("cat /disk/a.txt") and "\nbios\r" in run("cat /sys/install")
    assert "Err(Denied)" in run("selftest install-disk disk0")
    quit()
    print("ok  of two installed disks, it uses the one that it was started from")

    # What the kernel refuses, whoever asks
    before = {path: contents(path) for path in (SMALL, USED)}
    m = start_shell(SMALL, None, *medium(SHELL), *nvme(USED), "-cdrom", BAD)
    assert b"mounted on /disk" not in m.log
    for name, why in (("disk0", "NoSpace"), ("cdrom", "Denied"), ("disk7", "NotFound"), ("console", "NotFound"),
                      ("DISK1", "NotFound"), ("disk1x", "NotFound"), ("/dev/disk1", "NotFound"), ("", "NotFound")):
        assert f"Err({why})" in run(f"selftest install-disk {name}"), name
    assert "Err(Denied)" in run("selftest prepare-disk disk0")
    quit()
    m = start_shell(USED, None, "-device", "ich9-ahci,id=sata", *drive(SHELL, "medium"),
                    "-device", "ide-hd,drive=medium,bus=sata.0,bootindex=0", "-nic", "none")
    name = re.search(rb"(disk\d+): 66 MiB", m.log).group(1).decode()
    assert f"{name} {os.path.getsize(SHELL) // 512} medium" in run("cat /sys/install")
    assert "Err(Denied)" in run(f"selftest install-disk {name}")
    quit()
    assert {path: contents(path) for path in (SMALL, USED)} == before
    print("ok  wrong names, the medium, removable and small disks are refused")

    # Over the system that is there, with a record of every write
    with open(LOG, "wb"):
        system = Disk(USED)
        old = {s: system.read(s) for s in [*range(34), *range(system.sectors - 33, system.sectors)]}
    m = start_shell(SMALL, None, *medium(SHELL), "-drive", "if=none,id=target,driver=blklogwrites,file.driver=raw,"
                    f"file.file.driver=file,file.file.filename={USED},log.driver=file,log.filename={LOG}",
                    "-device", "nvme,drive=target,serial=1")
    run("selftest install-disk disk1", "installing on disk1: Ok(())", 120)
    quit()
    check_installed(USED, SHELL)
    with open(LOG, "rb") as f:
        cuts = check_power_cuts(f.read(), system.sectors, old)
    print(f"ok  a power cut at any of {cuts} points leaves the old system, none, or the new one")

    # The same with the real thing. The disk is slow, so that there is time.
    for percent in 0, 20, 70:
        m = start_shell(SMALL, None, *medium(SHELL), *nvme(USED, "throttling.bps-total=4000000"))
        run("selftest install-disk disk1")
        now = m.until(lambda: (p := progress()) and (p[0] != "writing" or p[1] >= percent) and p, "writing", 60)
        assert now[0] == "writing", now
        if percent == 0:
            assert "Err(Busy)" in run("selftest install-disk disk1")
        m.process.kill()
        m.process.wait()
        if percent == 0 and Disk(USED).read(0) != bytes(512):
            check_installed(USED, SHELL)  # before the first write: the old system
        else:
            check_nothing_starts(USED, whole=percent > 0)
    m = Machine(USED, None, "-nic", "none")
    m.wait_for("No bootable option or device was found", 120)
    assert b"Cerne" not in m.log
    quit()
    m = start_shell(SMALL, None, *medium(SHELL), *nvme(USED))
    run("selftest install-disk disk1", "installing on disk1: Ok(())", 120)
    quit()
    check_installed(USED, SHELL)
    print("ok  after a power cut nothing starts, and installing again works")

    # From here on, this disk is on another controller than before.
    SATA = "-device", "ich9-ahci,id=sata", *drive(USED, "target"), "-device", "ide-hd,drive=target,bus=sata.0,bootindex=0"
    small = contents(SMALL)
    for boot in 1, 2:
        m = start_shell(SMALL, None, *SATA, "-nic", "none")
        if boot == 1:
            run("write /disk/b.txt continua aqui")
        assert "continua aqui" in run("cat /disk/b.txt")
        assert "\ninstalled\r" in run("cat /sys/install")
        for name in "disk0", "disk1", "disk7":
            assert "Err(Denied)" in run(f"selftest install-disk {name}")
        m.serial("exit\r")
        assert m.end() == 33
    assert contents(SMALL) == small
    print("ok  files survive restarts, and the installed system installs nothing")
finally:
    if m.process.poll() is None:
        quit()
