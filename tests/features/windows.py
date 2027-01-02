"""Resizes, zooms, snaps and minimizes windows, of programs that behave well
and of others. They report their size in their titles."""
import os, sys, time
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK = "build/windows.img"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT")
    f.truncate(16 << 20)
RED, PAPER = "b3402e", "f7f5f0"
TITLE_H, BAR_H = 28, 26
WORK_H = 768 - BAR_H - 72


def place(w):
    return w.x, w.y, w.w, w.h


def pull(x, y, *steps):
    """Drag with the pointer, which stays where it gets to."""
    m.move(x, y)
    m.button(True)
    for step in steps:
        m._step(*step)
    m.button(False)


def framed(w):
    """The picture reaches the window's edges, so it has the window's size."""
    middle = (w.w // 2, w.h // 2)
    m.until(lambda: [m.pixel(*w.at(*p)) for p in ((1, middle[1]), (w.w - 3, middle[1]), (middle[0], w.h - 3), middle)]
            == [RED, RED, RED, PAPER], f"{w.title} fills its window")


def zoom(w):
    """Double click on the title bar"""
    m.move(w.x + 100, w.y - 10)
    for _ in range(2):
        m.button(True)
        m.button(False)


m = Machine(DISK, "")
try:
    m.start("Terminal")
    m.type("selftest frame F &\n")
    first = m.top("F 300x200")
    framed(first)

    pull(first.x + first.w + 1, first.y + 100, (60, 9))
    w = m.top("F 360x200")
    framed(w)
    pull(w.x + w.w, w.y + w.h, (20, 30), (20, 30))
    w = m.top("F 400x260")
    framed(w)
    assert (w.x, w.y) == (first.x, first.y)
    pull(w.x - 2, w.y - TITLE_H - 2, (-20, -10))
    w = m.top("F 420x270")
    assert (w.x, w.y) == (first.x - 20, first.y - 10)
    framed(w)
    print("ok  edges and corners can be dragged, and the program draws in the new size")
    pull(w.x - 2, w.y + w.h + 2, (100, -100), (100, -100), (100, -100), (100, -100))
    small = m.top("F 200x150")
    assert (small.x + small.w, small.y) == (w.x + w.w, w.y), "the other edges do not move"
    print("ok  but it does not get too small")

    zoom(small)
    w = m.top(f"F 1024x{WORK_H - TITLE_H}")
    assert (w.x, w.y) == (0, BAR_H + TITLE_H)
    framed(w)
    zoom(w)
    assert place(m.top("F 200x150")) == place(small)
    m.press("zoom F 200x150")
    m.press(f"zoom {w.title}")
    assert place(m.top("F 200x150")) == place(small)
    print("ok  a double click or the button zooms, and back")

    half = f"F 512x{WORK_H - TITLE_H}"
    pull(small.x + 100, small.y - 10, *[(-100, 0)] * 8)
    w = m.top(half)
    assert w.x == 0
    framed(w)
    pull(100, BAR_H + 10, *[(100, 0)] * 10)
    w = m.top(half)
    assert w.x == 512
    framed(w)
    # Its old size comes back when it is dragged off.
    pull(600, BAR_H + 10, (-100, 100))
    w = m.top("F 200x150")
    assert w.x < 500 < w.x + w.w and w.y - TITLE_H < BAR_H + 110 < w.y, place(w)
    print("ok  windows snap to the left and the right side")

    m.press("minimize F 200x150")
    m.top("Terminal")
    assert m.names("minimized") == ["F 200x150"]
    m.type("selftest frame bare G &\n")
    m.top("G 300x200")
    m.press("restore F 200x150")
    assert place(m.top("F 200x150")) == place(w)
    framed(w)
    m.press("minimize F 200x150")
    m.top("G 300x200")
    for title in ("Terminal", "G 300x200", "F 200x150"):
        m.key("alt", "tab")
        m.top(title)
    print("ok  minimized windows come back, and the keyboard goes to one that can be seen")

    m.key("alt", "tab")
    m.key("alt", "tab")
    g = m.top("G 300x200")
    assert m.pixel(g.x + 100, g.y + 1) == RED, "no title bar"
    pull(g.x + g.w, g.y + g.h, (50, 50))
    framed(m.top("G 350x250"))
    m.key("alt", "f4")
    m.top("Terminal")
    print("ok  windows without a title bar change their size, too")

    m.key("alt", "tab")
    w = m.top("F 200x150")
    at = w.at(100, 75)
    m.move(*at)
    m.key("h")
    m.top("F has a hand")
    m.until(lambda: m.pixel(at[0] + 5, at[1] + 10) == "ffffff", "the pointer is a hand")
    m.move(w.x + w.w + 1, w.y + 75)
    m.until(lambda: m.pixel(w.x + w.w - 3, w.y + 75) == "000000", "the pointer shows that an edge can be dragged")
    print("ok  the pointer changes its shape")

    m.key("z")
    m.top("F sleeps")
    pull(w.x + w.w, w.y + w.h, *[(3, 2)] * 20)
    w = m.top("F saw 2 (260, 190)")
    print("ok  a busy program gets the first size and the last")

    m.key("d")
    w = m.top("F is deaf")
    pull(w.x + w.w, w.y + w.h, (90, 90), (90, 90))
    w = m.top("F is deaf")
    assert (w.w, w.h) == (440, 370), place(w)
    zoom(w)
    m.until(lambda: m.top("F is deaf").w == 1024, "it is zoomed")
    zoom(m.top("F is deaf"))
    m.until(lambda: m.top("F is deaf").w == 440, "and back")
    m.press("minimize F is deaf")
    m.type("echo still here\n")
    m.press("restore F is deaf")
    m.press("close F is deaf")
    w = m.top("Terminal")
    pull(w.x + w.w, w.y + w.h, (-90, -90))
    m.until(lambda: m.top("Terminal").w == w.w - 90, "the terminal is smaller")
    print("ok  a program that never answers stops nobody")

    m.close_all()
    m.shut_down()
finally:
    if m.process.poll() is None:
        m.command("quit")
