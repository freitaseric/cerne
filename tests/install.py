"""Installs an application from a disc into a machine with an empty disk, uses
it, and finds it again after a restart. Run through ./run.sh test."""
import hashlib, os, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from qemu import Machine

DISK, APP = "build/install.img", "build/tarefas.iso"
RED, SELECTED = "b3402e", "cfe5de"


def check(condition, what):
    if not condition:
        if m.process.poll() is None:
            m.screen("build/install-failure.ppm")
        raise AssertionError(f"failed: {what}; see build/install-failure.ppm")
    print("ok ", what)


def count(color, w, x0=0, y0=0, x1=None, y1=None):
    """Pixels of a color in a part of a window"""
    (x0, y0), (x1, y1) = w.at(x0, y0), w.at(w.w if x1 is None else x1, w.h if y1 is None else y1)
    width, pixels = m.screen()
    want = bytes.fromhex(color)
    rows = (pixels[(y * width + x0) * 3:(y * width + x1) * 3] for y in range(y0, y1))
    return sum(row[i:i + 3] == want for row in rows for i in range(0, len(row), 3))


def until(condition, what, seconds=15):
    end = time.time() + seconds
    while not condition() and time.time() < end:
        time.sleep(0.2)
    check(condition(), what)


def checksum(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def open_installer():
    m.press("Applications")
    w = m.start("Installer")
    time.sleep(1)
    return w


def boot():
    machine = Machine(DISK, "")
    machine.wait_for("desktop: 1024x768")
    return machine


def title():
    """Which page the wizard shows, by the width of its title"""
    w = m.top("Installer")
    width, pixels = m.screen()
    ink = [x for y in range(w.y + 12, w.y + 52) for x in range(w.x + 14, w.x + 484)
           if pixels[(y * width + x) * 3:][:3].hex() == "23272e"]
    width = max(ink) - min(ink) if ink else 0
    return "done" if 50 < width < 64 else "other"


def update(version, size):
    """Make a package of a newer version, as large as that."""
    with open(APP, "rb") as f:
        disc = f.read()
    package = disc[21 * 2048:]
    lengths = [int.from_bytes(package[i:i + 4], "little") for i in (8, 12, 16)]
    parts, at = [], 20
    for n in lengths:
        parts.append(package[at:at + n])
        at += n
    parts[0] = parts[0].replace(b"version = 1.0.0", f"version = {version}".encode())
    parts[2] = parts[2].ljust(size, b"\x5a")
    data = b"CERNEAP1" + b"".join(len(p).to_bytes(4, "little") for p in parts) + b"".join(parts)
    data += hashlib.sha256(data).digest()
    head = bytearray(disc[:21 * 2048])
    record = head.index(b"APP.PKG;1") - 33
    head[record + 10:record + 18] = len(data).to_bytes(4, "little") + len(data).to_bytes(4, "big")
    data = data.ljust(-(-len(data) // 2048) * 2048 + 300 * 1024, b"\0")
    with open("build/update.iso", "wb") as f:
        f.write(head + data)


def wizard(disc, install):
    """Open the package on a disc from Files, and go through the pages."""
    m.insert(disc)
    time.sleep(1)
    m.start("Files")
    time.sleep(0.5)
    m.type("\n")
    time.sleep(3)
    m.type("\n")
    m.top("Installer")
    time.sleep(2)
    if install:
        m.type("\t\t ")  # Next
        time.sleep(0.5)
        m.type("\t \t\t\t ")  # accept the license, Next
        time.sleep(0.5)
        m.type("\t\t\t ")  # Install


def version_on_disk(version, what):
    """Ask in a terminal and read the answer off the screen."""
    w = m.start("Terminal")
    time.sleep(0.5)
    m.type("cat /disk/apps/tarefas/manifest\n")
    time.sleep(1)
    text = terminal_line(w, 4)
    m.close_all()
    check(f"version = {version}" == text, what)


def terminal_line(w, row):
    """Read a line of a terminal window by comparing its pixels with the font."""
    with open("font/src/spleen-8x16.bin", "rb") as f:
        font = f.read()
    glyphs = {font[c * 16:c * 16 + 16]: chr(c) for c in range(255, 31, -1)}
    width, pixels = m.screen()
    text = ""
    for column in range(60):
        rows = []
        for y in range(16):
            bits = 0
            for x in range(8):
                at = ((w.y + 4 + row * 16 + y) * width + w.x + 4 + column * 8 + x) * 3
                bits = bits * 2 + (pixels[at:at + 3].hex() == "d6dee0")
            rows.append(bits)
        text += glyphs.get(bytes(rows), "?")
    return text.strip()


# A disk with something on it must never be touched.
with open(DISK, "wb") as f:
    f.write(bytes(500_000) + b"my thesis" + bytes(8 << 20))
before = checksum(DISK)
m = Machine(DISK, "")
try:
    w = open_installer()
    m.type("\t ")
    until(lambda: count(RED, w) > 50, "a disk that is not empty is refused")
    m.command("quit")
    m.end()
    check(checksum(DISK) == before, "and not changed")

    with open(DISK, "wb") as f:
        f.truncate(32 << 20)
    m = Machine(DISK, "")
    w = open_installer()
    m.type("\t ")
    m.wait_for("disk0 mounted on /disk", 15)
    print("ok  an empty disk is set up")

    # A damaged package, and a disc of another kind
    with open(APP, "rb") as f:
        good = f.read()
    with open("build/damaged.iso", "wb") as f:
        f.write(good[:100_000] + bytes([good[100_000] ^ 1]) + good[100_001:])
    with open("build/other.iso", "wb") as f:
        f.write(bytes(i * 7 % 251 for i in range(1 << 20)))
    m.close_all()
    for disc in ("build/damaged.iso", "build/other.iso"):
        m.insert(disc)
        w = m.start("Files")
        m.type("\n")
        time.sleep(1.5)
        check(count(SELECTED, w, 0, 28, 440, 48) < 2000, f"{disc} shows no package")
        m.close_all()
        m.insert(None)
        time.sleep(0.5)

    wizard(APP, install=True)
    until(lambda: title() == "done", "the wizard gets to its end")
    m.type("\t\t ")  # Finish, and open it
    m.top("Tarefas")
    time.sleep(0.3)
    m.type("\tcomprar ração\nvacinar o gado\nCercar o PASTO\n")
    m.type("\t\t ")  # the first checkbox
    time.sleep(1)
    m.screen("build/install.ppm")
    m.close_all()

    # An update that is cancelled, and one that the power cut interrupts
    update("1.10.0", 3_500_000)
    wizard("build/update.iso", install=True)
    time.sleep(1)
    m.type("\t ")  # Cancel
    until(lambda: title() == "other", "an update can be cancelled")
    m.close_all()
    version_on_disk("1.0.0", "1.0.0 is still installed after cancelling")
    wizard("build/update.iso", install=True)
    time.sleep(1.5)
    m.process.kill()
    m.process.wait()
    m = boot()
    version_on_disk("1.0.0", "1.0.0 is still installed after a power cut")

    # Once more, to the end
    wizard("build/update.iso", install=True)
    until(lambda: title() == "done", "the update is installed", 90)
    m.type("\t\t ")
    m.top("Tarefas")
    m.close_all()
    version_on_disk("1.10.0", "the new version is registered")
    wizard(APP, install=False)
    check(title() == "other", "an older version is not installed over it")
    m.close_all()
    m.shut_down()

    m = Machine(DISK, "init=/bin/sh")
    m.wait_for("> ")
    m.serial("cat /disk/data/tarefas/tarefas.txt\r")
    m.wait_for("tarefas.txt\r\nx comprar ração\r\n- vacinar o gado\r\n- Cercar o PASTO\r\n", 10)
    print("ok  the data has survived all of this")
    m.serial("ls /disk/apps/tarefas\r")
    m.wait_for("apps/tarefas\r\n", 10)
    m.serial("exit\r")
    m.end()
    m.log += m.process.stdout.read()
    slots = [s for s in (b"  a/", b"  b/") if s in m.log]
    check(len(slots) == 1, "and only one version takes up space")
finally:
    if m.process.poll() is None:
        m.command("quit")
