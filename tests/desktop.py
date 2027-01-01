"""Uses the desktop like a person would, then checks what reached the disk.
Run through ./run.sh test."""
import os, sys, time
sys.path.insert(0, os.path.dirname(__file__))
from qemu import Machine

DISK = "build/desktop.img"
TERMINAL, EDITOR, FILES, CALCULATOR, MONITOR = ((x, 752) for x in (45, 125, 194, 278, 370))
SHUT_DOWN = (974, 752)
ACCENT_COLOR = "1f6f5c"  # title bar of the window that has the keyboard


def check(condition, what):
    if not condition:
        if m.process.poll() is None:
            m.screen("build/desktop-failure.ppm")
        raise AssertionError(f"failed: {what}; see build/desktop-failure.ppm")
    print("ok ", what)


def start(m, button, title_at):
    """Click a button in the panel and wait for its window."""
    m.click(*button)
    for _ in range(40):
        if m.pixel(*title_at) == ACCENT_COLOR:
            return
        time.sleep(0.1)
    check(False, f"a window appears at {title_at}")


m = Machine(DISK, "")
try:
    m.wait_for("desktop: 1024x768")
    time.sleep(0.5)

    start(m, TERMINAL, (300, 30))
    m.type("write /disk/a.txt Olá, AÇÃO! 1+1=2; ok?\n")
    start(m, EDITOR, (400, 58))
    m.type("primeira linha\nsegunda errada")
    for _ in range(6):
        m.key("backspace")
    m.type("certa")
    m.key("up")
    m.key("home")
    m.type("A ")
    m.key("ctrl", "s")
    m.type("nota.txt\n")
    time.sleep(0.5)
    start(m, CALCULATOR, (300, 86))
    m.type("1,5*4\n")
    m.drag(300, 86, 90, 60)
    check(m.pixel(430, 146) == ACCENT_COLOR and m.pixel(173, 86) != ACCENT_COLOR, "windows can be moved")
    m.key("alt", "f4")
    time.sleep(0.5)
    check(m.pixel(400, 58) == ACCENT_COLOR, "the next window gets the keyboard")
    start(m, FILES, (300, 114))
    start(m, MONITOR, (400, 142))
    m.screen("build/desktop.ppm")

    for _ in range(2):
        m.key("alt", "f4")
    time.sleep(0.5)
    m.key("alt", "tab")
    m.type("selftest rude-window\n")
    time.sleep(6)

    # Processes 3, 5 and 7 are the disk driver, the input driver and the desktop.
    m.type("kill 5\n")
    m.wait_for("driver ps2 (pid 5) ended with code 512")
    time.sleep(1.5)
    m.type("write /disk/b.txt teclado de volta\n")
    m.type("kill 3\n")
    m.wait_for("driver ide (pid 3) ended with code 512")
    m.type("write /disk/c.txt disco de volta\n")
    time.sleep(0.5)
    m.type("kill 7\n")
    m.wait_for("the desktop ended with code 512")
    time.sleep(2.5)
    start(m, TERMINAL, (300, 30))
    m.type("write /disk/d.txt tela de volta\n")
    time.sleep(0.5)
    print("ok  drivers and desktop come back after being killed")

    m.click(*SHUT_DOWN)
    m.button(True)  # the machine is gone before the button is released
    check(m.end() == 33, "shutting down")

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
