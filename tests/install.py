"""Installs an application from a disc into a machine with an empty disk, uses
it, and finds it again after a restart. Run through ./run.sh test."""
import hashlib, os, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from qemu import Machine

DISK, APP = "build/install.img", "build/tarefas.iso"
APPS = (440, 752)
# Entries count from the bottom: the last one in the menu is always here.
LAST = (480, 722)
GREEN, WHITE, PAPER, RED = "1f6f5c", "ffffff", "f7f5f0", "b3402e"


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
    until(lambda: m.log.count(b"mounted") or count(WHITE, 76, 110, 560, 200) > 20000, "an empty disk is set up")

    # A damaged copy of the package, and a disc of another kind
    with open(APP, "rb") as f:
        data = bytearray(f.read())
    data[100_000] ^= 1
    with open("build/damaged.iso", "wb") as f:
        f.write(data)
    with open("build/other.iso", "wb") as f:
        f.write(bytes(i * 7 % 251 for i in range(1 << 20)))
    for disc in ("build/damaged.iso", "build/other.iso"):
        m.insert(disc)
        until(lambda: count(RED, 60, 100, 580, 250) > 50, f"{disc} is refused")
        m.insert(None)
        until(lambda: count(RED, 60, 100, 580, 250) == 0, "the empty drive is noticed")

    m.insert(APP)
    until(lambda: count(GREEN, 70, 200, 300, 330) > 1000, "the application on the disc is offered")
    m.type("\t ")
    time.sleep(3)
    m.click(*APPS)
    m.click(*LAST)
    until(lambda: m.pixel(400, 58) == GREEN, "the installed application starts")
    m.click(200, 170)
    m.type("comprar ração\nvacinar o gado\nCercar o PASTO\n")
    m.type("\t\t ")  # the first checkbox
    time.sleep(1)
    m.screen("build/install.ppm")
    m.click(974, 752)
    m.button(True)
    check(m.end() == 33, "shutting down")

    m = Machine(DISK, "")
    m.wait_for("desktop: 1024x768")
    time.sleep(0.5)
    m.click(*APPS)
    m.click(*LAST)
    until(lambda: m.pixel(300, 30) == GREEN, "it is still installed after a restart")
    time.sleep(0.5)
    m.type("\t\t\t\t\t\t ")  # the button that removes the second item
    time.sleep(1)
    m.click(974, 752)
    m.button(True)
    m.end()

    m = Machine(DISK, "init=/bin/sh")
    m.wait_for("> ")
    m.serial("cat /disk/data/tarefas/tarefas.txt\r")
    m.wait_for("tarefas.txt\r\nx comprar ração\r\n- Cercar o PASTO\r\n", 10)
    print("ok  its data survives, too")
    m.serial("exit\r")
    m.end()
finally:
    if m.process.poll() is None:
        m.command("quit")
