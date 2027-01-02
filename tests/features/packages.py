"""Signed packages: making a key and signing, and what the installer does with
altered and unsigned packages, and with updates from somebody else. Run through
./run.sh test packages. package/ tests every byte and the signatures themselves."""
import hashlib, os, re, shutil, subprocess, sys
os.environ.setdefault("TEST_SECONDS", "600")
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine
from packing import package, variant

DISK, PACKAGES = "build/packages.img", "build/packages-test"
START = 21 * 2048  # of the package on a disc
HEAD = 52


def check(condition, what):
    assert condition, f"failed: {what}"
    print("ok ", what)


def read(path):
    with open(path, "rb") as f:
        return f.read()


def key_of(disc):
    return read(disc)[START + 8:START + 40].hex()


# --- On the developer's computer

shutil.rmtree(PACKAGES, ignore_errors=True)
home = {"CERNE_KEY": "", "XDG_CONFIG_HOME": f"{PACKAGES}/config"}
key_file = f"{PACKAGES}/config/cerne/publisher.key"
said = package("tarefas", PACKAGES, **home)
check(key_file in said and os.stat(key_file).st_mode & 0o777 == 0o600, "a key is made on first use, for this user only")
secret = read(key_file).decode().strip()
check(re.fullmatch("[0-9a-f]{64}", secret) and secret not in said, "and not shown")
made = read(f"{PACKAGES}/tarefas-1.0.0.cerne")
check("Made" not in package("tarefas", PACKAGES, **home) and read(f"{PACKAGES}/tarefas-1.0.0.cerne") == made, "then it is used again")
os.chmod(key_file, 0o644)
try:
    package("tarefas", PACKAGES, **home)
    raise SystemExit("failed: a key that others can read is used")
except subprocess.CalledProcessError:
    print("ok  a key that others can read is refused")

package("tarefas", PACKAGES)
GOOD = f"{PACKAGES}/tarefas.iso"
UPDATE, LATER = variant("1.1.0", PACKAGES), variant("3.0.0", PACKAGES)
STRANGER, AGAIN = variant("2.0.0", PACKAGES, "stranger"), variant("4.0.0", PACKAGES, "stranger")


# --- In the installer

def boot():
    machine = Machine(DISK, "")
    machine.start("Terminal")
    return machine


def page(title):
    """Wait for a page of the wizard. Keys typed from then on are for it."""
    m.top(f"{title} - Installer", 60)


def close():
    m.key("alt", "f4")
    m.top("Terminal", 60)


def opened(disc):
    """Open the package on a disc in the installer. Returns the page it shows."""
    m.insert(disc)
    while True:
        m.type("installer /cdrom &\n")
        end = " - Installer"
        title = m.until(lambda: next((w.title for w in m.windows()[-1:] if w.title.endswith(end)), None), "the installer opens", 60)
        if title != "There is no package" + end:  # the drive needs a moment
            return title.removesuffix(end)
        close()


def expect(disc, title, what):
    found = opened(disc)
    check(found == title, f"{what}: {found}")
    close()


def install():
    """From the first page to the end, without opening the application"""
    page("Install Tarefas")
    m.type("\t\t ")
    page("License")
    m.type("\t \t\t\t ")
    page("Options")
    m.type("\t\t\t ")
    page("Done")
    m.type("\t \t ")
    m.top("Terminal", 60)


with open(DISK, "wb") as f:
    f.write(b"CERNEFMT".ljust(16 << 20, b"\0"))
m = boot()
try:
    disc, data = read(GOOD), read(f"{PACKAGES}/tarefas-1.0.0.cerne")
    assert disc[START:START + len(data)] == data
    places = {"format": 7, "key": 9, "length of the license": 44, "id": data.index(b"tarefas"), "name": data.index(b"Tarefas"),
              "version": data.index(b"1.0.0"), "publisher": data.index(b"Eric"), "license": HEAD + int.from_bytes(data[40:44], "little") + 5,
              "program": len(data) // 2, "signature, R": len(data) - 64, "signature, S": len(data) - 32}
    bad = f"{PACKAGES}/bad.iso"
    for what, at in places.items():
        with open(bad, "wb") as f:
            at += START
            f.write(disc[:at] + bytes([disc[at] ^ 1]) + disc[at + 1:])
        expect(bad, "Package refused", f"one bit changed in the {what}")
    # What older versions of app.sh made: a checksum instead of a key and signature
    old = b"CERNEAP1" + data[40:-64]
    old += hashlib.sha256(old).digest()
    record = disc.index(b"APP.PKG;1") - 33
    size = len(old).to_bytes(4, "little") + len(old).to_bytes(4, "big")
    with open(bad, "wb") as f:
        f.write((disc[:record + 10] + size + disc[record + 18:START] + old).ljust(len(disc), b"\0"))
    expect(bad, "Package refused", "a package without signature")

    check(opened(GOOD) == "Install Tarefas", "a good package is offered")
    install()
    expect(GOOD, "Tarefas is installed", "the same once more")
    check(opened(STRANGER) == "Another publisher", "an update signed with another key is refused")
    close()
    expect(GOOD, "Tarefas is installed", "and has changed nothing")
    check(opened(UPDATE) == "Install Tarefas", "an update signed with the same key is offered")
    install()

    check(opened(STRANGER) == "Another publisher", "the key is remembered after an update")
    m.type("\t\t ")  # Remove installed version
    install()
    expect(LATER, "Another publisher", "after removing it, the other one is installed, and its key counts")
    m.close_all()
    m.shut_down()
    check(f"key = {key_of(STRANGER)}\n".encode() in read(DISK), "the whole key is on the disk")

    # As if an older Cerne had installed it, which knew nothing about keys: make
    # the sixth line of the manifest, "key = ...", something else.
    m = boot()
    m.type("editor /disk/apps/tarefas/manifest &\n")
    m.until(lambda: m.windows()[-1].title != "Terminal", "the editor opens")
    for _ in range(5):
        m.key("down")
    m.type("no ")
    m.key("ctrl", "s")
    close()
    m.press("Apps")
    m.start("Tarefas")
    m.key("alt", "f4")
    m.top("Terminal")
    print("ok  an application installed without signature still works")
    check(opened(LATER) == "Install Tarefas", "and can be updated")
    install()
    expect(AGAIN, "Another publisher", "from then on, its key counts")
    m.press("Apps")
    m.start("Installer")
    m.close_all()
    m.shut_down()
finally:
    if m.process.poll() is None:
        m.command("quit")
print("PACKAGES TEST PASSED")
