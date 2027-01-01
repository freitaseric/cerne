"""Two programs with windows: copies text in one and pastes it in the other.
Then the other mouse events, which the same programs report in their titles."""
import os, sys, time
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK = "build/clipboard.img"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT")
    f.truncate(16 << 20)


def has(title):
    m.until(lambda: any(w.title == title for w in m.windows()), f"a window {title!r}")


m = Machine(DISK, "")
try:
    m.start("Terminal")
    m.type("selftest window A &\n")
    m.top("A")
    m.key("v")
    m.top('A got ""')
    m.key("c")
    m.top("A copied")
    m.key("alt", "tab")
    m.top("Terminal")
    has("A was refused")
    m.type("selftest window B &\n")
    m.top("B")
    m.key("v")
    m.top('B got "from A: ação"')
    print("ok  one program copies, another pastes")
    print("ok  a program without the keyboard is refused")
    m.key("l")
    b = m.top("B copied a lot")
    print("ok  long texts fit, longer ones are refused")

    # The two overlap, and the terminal is above A.
    m.key("alt", "tab")
    a = m.top("A was refused")
    m.click(*b.at(280, 190), button="right")
    m.top("B right 280 190")
    m.click(*a.at(30, 40), button="right")
    m.top("A right 30 40")
    print("ok  the right button reaches a program and brings its window to the front")
    m.move(*a.at(70, 80))
    m.top("A hover 70 80")
    m.move(0, 0)
    m.top("A hover -1 -1")
    print("ok  programs learn where the pointer is, and when it leaves")
    m.move(*a.at(50, 50))
    m.top("A hover 50 50")
    m.key("z")
    m.top("A sleeps")
    for _ in range(20):
        m._step(2, 1)
    m.top("A saw 2 Some((90, 70))")
    print("ok  motion does not pile up")

    m.close_all()
    m.shut_down()
finally:
    if m.process.poll() is None:
        m.command("quit")
