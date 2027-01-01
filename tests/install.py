"""Installs an application from a disc into a machine with an empty disk, uses
it, and finds it again after a restart. Run through ./run.sh test."""
import hashlib, os, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from qemu import Machine

DISK, APP = "build/install.img", "build/tarefas.iso"
APPS, FILES = (440, 752), (194, 752)
# Entries count from the bottom: the last one in the menu is always here.
LAST = (480, 722)
GREEN, RED, SELECTED = "1f6f5c", "b3402e", "cfe5de"


def check(condition, what):
    if not condition:
        if m.process.poll() is None:
            m.screen("build/install-failure.ppm")
        raise AssertionError(f"failed: {what}; see build/install-failure.ppm")
    print("ok ", what)


def count(color, x0, y0, x1, y1):
    """Pixels of a color in a part of the screen"""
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


def open_installer(entry):
    m.click(*APPS)
    m.click(*entry)
    until(lambda: m.pixel(400, 30) == GREEN, "the installer opens from the menu")
    time.sleep(1)


def boot():
    machine = Machine(DISK, "")
    machine.wait_for("desktop: 1024x768")
    time.sleep(0.5)
    return machine


def close_all():
    for _ in range(4):
        m.key("alt", "f4")
        time.sleep(0.3)


def title():
    """Which page the wizard (the second window) shows, by the width of its title"""
    width, pixels = m.screen()
    ink = [x for y in range(90, 130) for x in range(130, 600)
           if pixels[(y * width + x) * 3:][:3].hex() == "23272e"]
    width = max(ink) - min(ink) if ink else 0
    return "done" if 50 < width < 64 else "other"


def app_is_open():
    """The wizard is wider than the application, which takes its place or the next."""
    return m.pixel(600, 58) != GREEN and GREEN in (m.pixel(480, 58), m.pixel(480, 86))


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
    m.click(*FILES)
    until(lambda: m.pixel(300, 30) == GREEN, "Files opens")
    time.sleep(0.5)
    m.type("\n")
    time.sleep(3)
    m.type("\n")
    until(lambda: m.pixel(500, 58) == GREEN, "the package opens in a wizard")
    time.sleep(2)
    if install:
        m.type("\t\t ")  # Next
        time.sleep(0.5)
        m.type("\t \t\t\t ")  # accept the license, Next
        time.sleep(0.5)
        m.type("\t\t\t ")  # Install


def version_on_disk(version, what):
    """Ask in a terminal and read the answer off the screen."""
    m.click(45, 752)
    until(lambda: m.pixel(400, 30) == GREEN, "the terminal opens")
    time.sleep(0.5)
    m.type("cat /disk/apps/tarefas/manifest\n")
    time.sleep(1)
    text = terminal_line(4)
    close_all()
    check(f"version = {version}" == text, what)


def terminal_line(row):
    """Read a line of the first terminal window by comparing its pixels with the font."""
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
                at = ((54 + row * 16 + y) * width + 64 + column * 8 + x) * 3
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
    m.wait_for("desktop: 1024x768")
    time.sleep(0.5)
    open_installer(LAST)
    m.type("\t ")
    until(lambda: count(RED, 60, 50, 580, 300) > 50, "a disk that is not empty is refused")
    m.command("quit")
    m.end()
    check(checksum(DISK) == before, "and not changed")

    with open(DISK, "wb") as f:
        f.truncate(32 << 20)
    m = Machine(DISK, "")
    m.wait_for("desktop: 1024x768")
    time.sleep(0.5)
    open_installer(LAST)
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
    m.key("alt", "f4")
    for disc in ("build/damaged.iso", "build/other.iso"):
        m.insert(disc)
        m.click(*FILES)
        until(lambda: m.pixel(300, 30) == GREEN, "Files opens")
        m.type("\n")
        time.sleep(1.5)
        check(count(SELECTED, 60, 78, 500, 98) < 2000, f"{disc} shows no package")
        m.key("alt", "f4")
        m.insert(None)
        time.sleep(0.5)

    wizard(APP, install=True)
    until(lambda: title() == "done", "the wizard gets to its end")
    m.type("\t\t ")  # Finish, and open it
    until(app_is_open, "the application opens")
    m.type("\tcomprar ração\nvacinar o gado\nCercar o PASTO\n")
    m.type("\t\t ")  # the first checkbox
    time.sleep(1)
    m.screen("build/install.ppm")
    close_all()

    # An update that is cancelled, and one that the power cut interrupts
    update("1.10.0", 3_500_000)
    wizard("build/update.iso", install=True)
    time.sleep(1)
    m.type("\t ")  # Cancel
    until(lambda: title() == "other", "an update can be cancelled")
    close_all()
    version_on_disk("1.0.0", "1.0.0 is still installed after cancelling")
    wizard("build/update.iso", install=True)
    time.sleep(1.5)
    m.process.kill()
    os.system("pkill -9 -f build/install.img")
    m.process.wait()
    m = boot()
    version_on_disk("1.0.0", "1.0.0 is still installed after a power cut")

    # Once more, to the end
    wizard("build/update.iso", install=True)
    until(lambda: title() == "done", "the update is installed", 90)
    m.type("\t\t ")
    until(app_is_open, "the new version opens")
    close_all()
    version_on_disk("1.10.0", "the new version is registered")
    wizard(APP, install=False)
    check(title() == "other", "an older version is not installed over it")
    close_all()
    m.click(974, 752)
    m.button(True)
    check(m.end() == 33, "shutting down")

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
