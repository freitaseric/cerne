"""Editing in a program made with Seiva, apps/vitrine: types, selects, copies,
pastes and undoes. What it copies is pasted into another program, whose title
then tells what it was."""
import os, subprocess, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK, BIN = "build/seiva.img", "target/x86_64-unknown-none/release"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT")
    f.truncate(16 << 20)
subprocess.run(["./app.sh", "package", "vitrine"], check=True)
# It is not in /bin by itself. QEMU takes the last list of modules.
programs = [p.removesuffix(".rs") for p in os.listdir("user/src/bin")] + os.listdir("system") + ["vitrine"]
modules = ",".join(f"{BIN}/{p}" for p in programs if os.path.exists(f"{BIN}/{p}"))

SAVED, CHANGED = "notas.txt - Vitrine", "* notas.txt - Vitrine"


def switch(title):
    """Go on to the next window until this one has the keyboard."""
    for _ in range(3):
        before = m.windows()[-1].title
        m.key("alt", "tab")
        m.until(lambda: m.windows()[-1].title != before, "another window gets the keyboard")
        if m.windows()[-1].title.startswith(title):
            return
    raise AssertionError(f"no window {title!r}")


def copied(text):
    """Check what the program copies, with everything selected."""
    m.key("ctrl", "a")
    m.key("ctrl", "c")
    # The clipboard is only for the program with the keyboard. Once the title
    # shows the next keys, the program has copied, and may lose it.
    title = m.windows()[-1].title
    m.key("ctrl", "1")
    m.top("Vitrine")
    m.key("ctrl", "2")
    m.top(title)
    switch("B")
    m.key("v")
    m.top(f'B got "{text}"')
    switch(title)


m = Machine(DISK, "", "-initrd", modules)
try:
    m.start("Terminal")
    m.type("selftest window B &\n")
    m.top("B")
    m.key("alt", "tab")
    m.top("Terminal")
    m.type("vitrine &\n")
    m.top("Vitrine")
    m.key("ctrl", "2")
    w = m.top(SAVED)
    print("ok  a shortcut changes the page, and the title follows")

    white = [(w.w - 40, w.h // 2), (980, 400)]  # in the text, before and after
    m.press(f"zoom {SAVED}")
    m.until(lambda: m.windows()[-1].w == 1024 and m.pixel(*white[1]) == "ffffff", "its layout follows the window's size")
    m.press(f"zoom {SAVED}")
    m.until(lambda: m.windows()[-1].w == w.w and m.pixel(*w.at(*white[0])) == "ffffff", "and back")
    print("ok  it can be resized")

    m.key("ctrl", "a")
    m.type("um dois cão")
    m.top(CHANGED)
    m.key("ctrl", "shift", "left")
    m.key("ctrl", "c")
    m.key("end")
    m.key("ctrl", "v")
    copied("um dois cãocão")
    print("ok  typing, selecting with the keyboard, copying and pasting")
    m.key("end")
    m.key("ctrl", "z")
    copied("um dois cão")
    m.key("ctrl", "shift", "z")
    copied("um dois cãocão")
    print("ok  undoing and doing again")

    # The text begins at (24, 142); a letter is 8 wide.
    x, y = w.at(24 + 4 * 8, 150)
    m.click(x, y)
    m.button(True)
    m.button(False)
    m.key("ctrl", "x")
    copied("um  cãocão")
    m.key("ctrl", "z")
    m.drag(*w.at(24, 150), 3 * 8, 0)
    m.button(False)
    m.key("delete")
    copied("dois cãocão")
    print("ok  selecting with the mouse")

    m.click(*w.at(200, 300), button="right")
    m.key("down")  # to Undo, the first item
    m.key("ret")
    copied("um dois cãocão")
    print("ok  a context menu")

    for page, title in (("Lista", "Vitrine"), ("Texto", CHANGED)):
        m.press("menu Exibir")
        m.press(page)
        m.top(title)
    for item in ("Selecionar tudo", "Recortar"):
        m.press("menu Editar")
        m.press(item)
    m.press("menu Editar")
    m.until(lambda: "Recortar" in m.names("disabled"), "nothing is left to cut")
    m.press("Desfazer")
    copied("um dois cãocão")
    print("ok  its menus in the bar")

    m.key("ctrl", "s")
    m.top(SAVED)
    m.key("alt", "f4")
    m.until(lambda: all("Vitrine" not in w.title for w in m.windows()), "it closes")
    print("ok  a saved text is not asked about")
    m.close_all()
    m.shut_down()
finally:
    if m.process.poll() is None:
        m.command("quit")
