"""Starts, switches between and closes programs with nothing but the Dock and
the menus. Pins one, and finds it after a restart. Chooses from a program's
menus, also of one that sends bad menus or does not answer."""
import os, sys, time
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK = "build/dock.img"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT")
    f.truncate(16 << 20)


def titles():
    return [w.title for w in m.windows()]


def shows(kind, name):
    m.until(lambda: name in m.names(kind), f"{kind} {name!r}")


def choose(*names):
    """Click on a title in the bar, and then on an item."""
    for name in names:
        m.press(name)


def dock_menu(program, item):
    m.press(program, button="right")
    m.press(item)


m = Machine(DISK, "")
try:
    m.start("Terminal")
    m.start("Calculator")
    shows("open", "Calculator")
    assert m.names("open") == ["Terminal", "Calculator"]
    m.press("Terminal")
    m.top("Terminal")
    m.press("Calculator")
    m.top("Calculator")
    at = m.place("Files")
    for _ in range(2):
        m.move(*at)
        m.button(True)
        m.button(False)
    m.top("Files")
    time.sleep(1)
    assert titles() == ["Terminal", "Calculator", "Files"]
    print("ok  the Dock starts programs, also with a double click, and switches")
    dock_menu("Files", "Quit")
    m.top("Calculator")
    m.press("minimize Calculator")
    m.top("Terminal")
    m.press("Calculator")
    m.top("Calculator")
    dock_menu("Calculator", "New window")
    m.until(lambda: titles().count("Calculator") == 2, "a second one")
    assert m.names("open") == ["Terminal", "Calculator", "Calculator"]
    choose("menu Calculator", "Quit")
    m.until(lambda: titles().count("Calculator") == 1, "only one is closed")
    choose("menu Calculator", "Close window")
    m.top("Terminal")
    m.until(lambda: m.names("open") == ["Terminal"], "the Dock shows what is open")
    print("ok  it restores and closes them, and so does the menu that every program has")

    m.type("selftest menus M &\n")
    m.top("M 2")
    choose("menu Things", "First")
    m.top("M 2 menu 2")
    shows("button", "menu More")
    m.move(*m.place("menu Things"))
    m.button(True)
    shows("button", "Last")
    m.move(*m.place("menu More"))
    shows("button", "Seven")
    m.move(*m.place("menu Things"))
    at = m.place("Last")
    m.move(*at)
    shows("chosen", "Last")
    m.button(False)
    m.top("M 2 menu 20")
    print("ok  a program's menus, by clicking and by dragging")
    m.press("menu Things")
    shows("disabled", "Never")
    m.click(at[0], at[1] - 33)
    shows("button", "Last")  # still open
    m.press("menu Things")
    m.until(lambda: "Last" not in m.names("button"), "a second click closes it")
    assert titles()[-1] == "M 2 menu 20"
    m.key("ctrl", "f2")
    shows("chosen", "About this computer")
    for key, item in [("left", "Seven"), ("left", "First"), ("down", "Last"), ("down", "First"), ("up", "Last")]:
        m.key(key)
        shows("chosen", item)
    m.key("esc")
    m.key("ctrl", "k")
    m.top("M 2 key")
    m.key("ctrl", "f2")
    for key in ("right", "right", "down", "ret"):
        m.key(key)
    m.top("M 2 menu 20")
    print("ok  and with the keyboard; shortcuts reach the program as keys")

    m.key("b")
    m.top("M 2 was refused")
    choose("menu More", "Seven")
    m.top("M 2 menu 7")
    m.key("l")
    m.top("M 2 has more")
    m.press("menu Long")
    shows("button", "Item 1")
    assert "Item 60" not in m.names("button")
    for _ in range(40):
        m.button(True, "wheel-down")
        m.button(False, "wheel-down")
    shows("button", "Item 1")  # the pointer was not over it
    m.move(*m.place("Item 5"))
    for _ in range(40):
        m.button(True, "wheel-down")
        m.button(False, "wheel-down")
    m.press("Item 60")
    m.top("M 2 menu 60")
    m.press("menu Long")
    m.key("up")
    shows("chosen", "Item 60")
    m.key("ret")
    print("ok  bad menus change nothing, and long ones can be scrolled")

    m.press("Terminal")
    m.top("Terminal")
    m.until(lambda: "menu Long" not in m.names("button"), "the bar follows the active program")
    m.press("Selftest")
    m.top("M 2 menu 60")
    assert titles()[0] == "Terminal", "all its windows come to the front"
    m.press("minimize M 2 menu 60")
    m.top("M 1")
    dock_menu("Selftest", "M 2 menu 60")
    m.top("M 2 menu 60")
    print("ok  a program with two windows")

    m.key("z")
    m.top("M 2 sleeps")
    started = time.time()
    choose("menu Long", "Item 3")
    choose("menu Selftest", "Minimize")
    m.top("M 1")
    m.press("Terminal")
    m.top("Terminal")
    m.press("Selftest", button="right")
    shows("button", "M 2 sleeps")
    m.key("esc")
    assert time.time() - started < 7, "the program was still asleep"
    m.until(lambda: "M 2 menu 3" in m.names("minimized"), "it gets the choice later")
    dock_menu("Selftest", "Quit")
    m.until(lambda: titles() == ["Terminal"], "both windows close")
    print("ok  a program that does not answer stops nobody")

    m.type("selftest install 30\n")
    m.type("selftest frame Done &\n")
    m.top("Done 300x200", 60)
    m.press("Applications")
    shows("button", "Copy 10")
    assert "Copy 39" not in m.names("button")
    m.key("up")
    m.press("Copy 39")
    m.top("Calculator")
    shows("button", "menu Copy 39")
    dock_menu("Copy 39", "Keep in Dock")
    dock_menu("Monitor", "Remove from Dock")
    choose("menu Copy 39", "Quit")
    m.top("Done 300x200")
    pinned = ["Terminal", "Editor", "Files", "Calculator", "Copy 39"]
    dock = [name for name in m.names("button") if name in pinned + ["Monitor"]]
    assert dock == pinned, dock
    print("ok  the list of applications can be longer than the screen; pinning")

    choose("menu Cerne", "Shut down")
    m.key("esc")
    choose("menu Cerne", "About this computer")
    m.until(lambda: any("MiB" in name for name in m.names("disabled")), "the system describes itself")
    m.key("esc")
    m.close_all()
    m.shut_down()

    m = Machine(DISK, "")
    m.press("Copy 39")
    m.top("Calculator", 60)
    assert m.names("open") == ["Copy 39"] and "Monitor" not in m.names("button")
    m.close_all()
    m.shut_down()

    # Without a disk, there is nothing to remember it on.
    with open(DISK, "wb") as f:
        f.truncate(16 << 20)
    m = Machine(DISK, "")
    dock_menu("Monitor", "Remove from Dock")
    m.until(lambda: "Monitor" not in m.names("button"), "it is removed")
    m.press("Applications")
    m.press("Monitor")
    m.top("Monitor")
    m.close_all()
    m.shut_down()
    print("ok  what is pinned is still there after a restart, and it works without a disk, too")
finally:
    if m.process.poll() is None:
        m.command("quit")
