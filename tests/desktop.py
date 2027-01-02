"""Uses the desktop like a person would, then checks what reached the disk.
Run through ./run.sh test. Arguments, for tests of other hardware: the disk image,
the driver of keyboard and mouse, options for QEMU."""
import os, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from qemu import ACTIVE_BAR, Machine

DISK, INPUT, *OPTIONS = sys.argv[1:] or ["build/desktop.img", "ps2"]
PICTURE, FAILURE = DISK.replace(".img", ".ppm"), DISK.replace(".img", "-failure.ppm")


def check(condition, what):
    if not condition:
        if m.process.poll() is None:
            m.screen(FAILURE)
        raise AssertionError(f"failed: {what}; see {FAILURE}")
    print("ok ", what)


m = Machine(DISK, "", *OPTIONS)
try:
    m.wait_for(" mouse")
    m.start("Terminal")
    m.type("write /disk/a.txt Olá, AÇÃO! 1+1=2; ok?\n")
    m.start("Editor", "Untitled - Editor")
    m.type("primeira linha\nsegunda errada")
    for _ in range(6):
        m.key("backspace")
    m.type("certa")
    m.key("up")
    m.key("home")
    m.type("A ")
    m.key("ctrl", "s")
    m.type("nota.txt\n")
    m.top("/disk/nota.txt - Editor")
    before = m.start("Calculator")
    m.type("1,5*4\n")
    m.drag(before.x + 100, before.y - 12, 90, 60)
    after = m.top("Calculator")
    check((after.x, after.y) == (before.x + 90, before.y + 60), "windows can be moved")
    bar = (after.x + after.w - 40, after.y - 20)
    m.until(lambda: m.pixel(*bar) == ACTIVE_BAR, "the title bar shows who has the keyboard")
    m.key("alt", "f4")
    m.top("/disk/nota.txt - Editor")
    print("ok  the next window gets the keyboard")
    m.start("Files")
    m.start("Monitor")
    time.sleep(0.3)
    m.screen(PICTURE)

    for _ in range(2):
        m.key("alt", "f4")
    m.top("/disk/nota.txt - Editor")
    m.key("alt", "tab")
    m.top("Terminal")
    m.type("selftest rude-window\n")
    m.top("It stood firm", 60)
    m.key("alt", "f4")
    m.top("Terminal")

    found = m.log.count(b" mouse")
    m.type(f"kill {INPUT}\n")
    m.wait_for(f"driver {INPUT} (", 10)
    m.wait_for("ended with code 512")
    m.until(lambda: m.windows() and m.log.count(b" mouse") > found, "the mouse is found again")
    time.sleep(1.5)
    m.type("write /disk/b.txt teclado de volta\n")
    m.type("kill ide\n")
    m.wait_for("driver ide", 10)
    m.type("write /disk/c.txt disco de volta\n")
    time.sleep(0.5)
    started = m.log.count(b"desktop: 1024x768")
    m.type("kill desktop\n")
    m.wait_for("the desktop ended with code 512")
    m.until(lambda: m.windows() == [] and m.log.count(b"desktop: 1024x768") > started, "the desktop starts again")
    m.start("Terminal")
    m.type("write /disk/d.txt tela de volta\n")
    time.sleep(0.5)
    print("ok  drivers and desktop come back after being killed")

    m.shut_down()
    print("ok  shutting down")

    m = Machine(DISK, "init=/bin/sh")
    m.wait_for("> ")
    want = {
        "a.txt": "Olá, AÇÃO! 1+1=2; ok?",
        "nota.txt": "A primeira linha\r\nsegunda certa",
        "rude.txt": "the desktop stood firm",
        "b.txt": "teclado de volta",
        "c.txt": "disco de volta",
        "d.txt": "tela de volta",
    }
    for name, text in want.items():
        m.serial(f"cat /disk/{name}\r")
        m.wait_for(f"cat /disk/{name}\r\n{text}", 10)
        print("ok ", name, "has the right contents")
    m.serial("exit\r")
    check(m.end() == 33, "the disk is intact after a restart")
finally:
    if m.process.poll() is None:
        m.command("quit")
