"""Installs an application from a disc into a machine with an empty disk, uses
it, and finds it again after a restart. Run through ./run.sh test."""
import hashlib, os, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from qemu import Machine
from packing import package, variant

DISK, PACKAGES = "build/install.img", "build/install-test"
APP = f"{PACKAGES}/tarefas.iso"
RED, SELECTED = "b3402e", "cfe5de"


def check(condition, what):
    if not condition:
        if m.process.poll() is None:
            m.screen("build/install-failure.ppm")
        raise AssertionError(f"failed: {what}; see build/install-failure.ppm")
    print("ok ", what)


def count(color, w, x0=0, y0=0, x1=None, y1=None, off=0):
    """Pixels of a color in a part of a window. Each part of it may be `off` by
    so much: letters have smooth edges."""
    (x0, y0), (x1, y1) = w.at(x0, y0), w.at(w.w if x1 is None else x1, w.h if y1 is None else y1)
    width, pixels = m.screen()
    want = bytes.fromhex(color)
    rows = (pixels[(y * width + x0) * 3:(y * width + x1) * 3] for y in range(y0, y1))
    return sum(all(abs(a - b) <= off for a, b in zip(row[i:i + 3], want)) for row in rows for i in range(0, len(row), 3))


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


def page(title, seconds=30):
    """Wait for a page of the wizard. Keys typed from then on are for it."""
    return m.top(f"{title} - Installer", seconds)


def wizard(disc, first):
    """Open the package on a disc from Files, and go through the pages if it can
    be installed."""
    m.insert(disc)
    time.sleep(1)
    m.start("Files")
    time.sleep(0.5)
    m.type("\n")
    time.sleep(3)
    m.type("\n")
    page(first)
    if first == "Install Tarefas":
        m.type("\t\t ")  # Next
        page("License")
        m.type("\t \t\t\t ")  # accept it, Next
        page("Options")
        m.type("\t\t\t ")  # Install


def version_on_disk(version, what):
    """Ask in a terminal and read the answer off the screen."""
    w = m.start("Terminal")
    time.sleep(0.5)
    m.type(f"{LETTERS}\n")  # not a command, but the prompt shows it
    m.type("cat /disk/apps/tarefas/manifest\n")
    time.sleep(1)
    glyphs = {cell: c for cell, c in zip(terminal_line(w, 1)[2:], LETTERS)}
    assert len(glyphs) == len(LETTERS), "no two look the same"
    text = "".join(glyphs.get(cell, " " if len(set(cell)) == 1 else "?") for cell in terminal_line(w, 6))
    m.close_all()
    check(f"version = {version}" == text.strip(), what)


LETTERS = "0123456789.=abcdefghijklmnopqrstuvwxyz"


def terminal_line(w, row):
    """The pixels of each character in a line of a terminal window"""
    width, pixels = m.screen()
    cells = []
    for column in range(60):
        starts = (((w.y + 4 + row * 16 + y) * width + w.x + 4 + column * 8) * 3 for y in range(16))
        cells.append(tuple(pixels[at + x:at + x + 3] for at in starts for x in range(0, 24, 3)))
    return cells


package("tarefas", PACKAGES)
# As large as allowed, so that there is time to interrupt it
UPDATE = variant("1.10.0", PACKAGES, size=4 << 20)

# A disk with something on it must never be touched.
with open(DISK, "wb") as f:
    f.write(bytes(500_000) + b"my thesis" + bytes(8 << 20))
before = checksum(DISK)
m = Machine(DISK, "")
try:
    w = open_installer()
    assert count(RED, w, off=60) == 0
    m.type("\t ")
    until(lambda: count(RED, w, off=60) > 50, "a disk that is not empty is refused")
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

    wizard(APP, "Install Tarefas")
    page("Done")
    print("ok  the wizard gets to its end")
    m.type("\t\t ")  # Finish, and open it
    m.top("Tarefas")
    time.sleep(0.3)
    m.type("\tcomprar ração\nvacinar o gado\nCercar o PASTO\n")
    m.type("\t\t ")  # the first checkbox
    time.sleep(1)
    m.screen("build/install.ppm")
    m.close_all()

    # An update that is cancelled, and one that the power cut interrupts
    wizard(UPDATE, "Install Tarefas")
    page("Installing Tarefas")
    m.type("\t ")  # Cancel
    page("Not installed")
    print("ok  an update can be cancelled")
    m.close_all()
    version_on_disk("1.0.0", "1.0.0 is still installed after cancelling")
    wizard(UPDATE, "Install Tarefas")
    page("Installing Tarefas")
    time.sleep(0.5)
    m.process.kill()
    m.process.wait()
    m = boot()
    version_on_disk("1.0.0", "1.0.0 is still installed after a power cut")

    # Once more, to the end
    wizard(UPDATE, "Install Tarefas")
    page("Done", 120)
    print("ok  the update is installed")
    m.type("\t\t ")
    m.top("Tarefas")
    m.close_all()
    version_on_disk("1.10.0", "the new version is registered")
    wizard(APP, "Tarefas is installed")
    print("ok  an older version is not installed over it")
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
