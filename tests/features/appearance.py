"""What text and icons look like: a page of apps/vitrine with all of them is, on
Cerne's screen, the same as on this computer, to the last pixel. The Dock shows
the icons of installed applications."""
import os, subprocess, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine
from packing import package

DISK, BIN, PIXELS = "build/appearance.img", "target/x86_64-unknown-none/release", "build/appearance.rgb"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT")
    f.truncate(16 << 20)
package("vitrine", "build/appearance")
version = subprocess.run(["rustc", "-vV"], check=True, capture_output=True, text=True).stdout
host = next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))
subprocess.run(["cargo", "test", "-q", "-p", "vitrine", "--target", host], check=True,
               env=os.environ | {"VITRINE_PONTOS": os.path.abspath(PIXELS)})
with open(PIXELS, "rb") as f:
    expected = f.read()
programs = [p.removesuffix(".rs") for p in os.listdir("user/src/bin")] + os.listdir("system") + ["vitrine"]
modules = ",".join(f"{BIN}/{p}" for p in programs if os.path.exists(f"{BIN}/{p}"))

m = Machine(DISK, "", "-initrd", modules)
try:
    m.start("Terminal")
    m.type("selftest install 2\n")
    m.type("vitrine &\n")
    w = m.top("Vitrine")
    m.key("ctrl", "6")
    assert len(expected) == w.w * w.h * 3

    def same():
        width, pixels = m.screen("build/appearance.ppm")
        # The corners at the bottom are round.
        for y in range(w.h - 12):
            at = ((w.y + y) * width + w.x) * 3
            if pixels[at:at + w.w * 3] != expected[y * w.w * 3:][:w.w * 3]:
                return False
        return True
    m.until(same, "the page looks as it should")
    assert len({expected[i:i + 3] for i in range(0, len(expected), 3)}) > 500, "smooth edges and many colors"
    print("ok  all text styles, icons and symbols")

    for name in ("Copy 10", "Copy 11"):
        m.press("Applications")
        m.press(name)
        m.until(lambda: name in m.names("open"), f"{name} starts")
    m.move(500, 300)
    m.until(lambda: m.pixel(*m.place("Copy 10")) == "d01060", "its own icon")
    generic = m.pixel(*m.place("Copy 11"))
    assert generic not in ("d01060", "000000"), generic
    print("ok  an application's icon.png, and a damaged one")
    m.close_all()
    m.shut_down()
finally:
    if m.process.poll() is None:
        m.command("quit")
