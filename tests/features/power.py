"""Turning off and restarting as on a PC, that is without `exit=qemu`: started in
both ways, with every kind of disk, with unsaved work, and where it is not
possible. Run through ./run.sh test power."""
import os, sys
os.environ.update(EXIT="", REBOOT="reset")  # for run.sh
os.environ.setdefault("TEST_SECONDS", "900")
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK, TRACE = "build/power.img", "build/power-trace.log"


def new_disk():
    with open(DISK, "wb") as f:
        f.write(b"CERNEFMT")
        f.truncate(16 << 20)


def menu(*names):
    for name in ("menu Cerne", *names):
        m.press(name)


def has_desktop(start=0):
    m.wait_for("\tend", 240, start)


def write(name):
    """A file, right before the system ends"""
    m.start("Terminal")
    m.type(f"write /disk/{name} text of {name}\nexit\n")
    m.until(lambda: m.windows() == [], "the shell ends", 60)


def restart():
    start = len(m.log)
    menu("Restart", "Really?")
    m.wait_for("Cerne kernel", 120, start)
    has_desktop(m.log.index(b"Cerne kernel", start))
    assert b"PANIC" not in m.log


def is_off():
    # This is the only way out: a reset starts the machine again.
    assert m.end(120) == 0, "turning off"


def check(*names, **more):
    """Start a shell, look for the files, and turn off."""
    global m
    m = Machine(DISK, "init=/bin/sh", **more)
    m.wait_for("> ", 240)
    for name in names:
        m.serial(f"cat /disk/{name}\r")
        m.wait_for(f"\ntext of {name}", 60)
    m.serial("exit\r")
    is_off()


m = None
try:
    for uefi in False, True:
        how = "UEFI" if uefi else "Multiboot"
        new_disk()
        m = Machine(DISK, "", uefi=uefi)
        has_desktop()
        write("a")
        restart()
        print(f"ok  {how}: restarting leads back to the desktop")
        write("b")
        menu("Shut down", "Really?")
        is_off()
        check("a", "b", uefi=uefi)
        print(f"ok  {how}: turning off; files written right before are there")

    # Each kind of disk has to be told. 0xE7, 0xEA: flush; 0xE0: standby
    for kind, devices, event, expected in (
        ("nvme", ["-device", "nvme,drive=disk,serial=1"], "pci_nvme_mmio_shutdown_set", "shutdown bit set"),
        ("ahci", ["-device", "ich9-ahci,id=sata", "-device", "ide-hd,bus=sata.0,drive=disk"], "ide_bus_exec_cmd", "cmd 0xe0"),
        ("ide", ["-device", "ide-hd,drive=disk"], "ide_bus_exec_cmd", "cmd 0xe0"),
    ):
        new_disk()
        m = Machine(DISK, "init=/bin/sh", *devices, "-trace", event, "-D", TRACE, drive="if=none,id=disk")
        m.wait_for("> ", 120)
        m.serial("write /disk/c text of c\r")
        m.serial("exit\r")
        is_off()
        assert b"could not stop" not in m.log and b"did not end" not in m.log, m.recent()
        with open(TRACE) as f:
            last = f.read().strip().split("\n")[-2:]
        assert expected in last[-1], last
        assert "ide" not in event or "cmd 0xe7" in last[0] or "cmd 0xea" in last[0], last
        check("c")
        print(f"ok  {kind}: the disk is stopped in order")

    # Unsaved work
    m = Machine(DISK, "")
    has_desktop()
    m.start("Editor", "Untitled - Editor")
    m.type("abc")
    m.start("Terminal")
    menu("Shut down", "Really?")
    m.until(lambda: [w.title[-6:] for w in m.windows()] == ["Editor"], "only the editor asks")
    menu("Restart")
    m.place("Without saving?")
    m.key("esc")
    m.click(*m.windows()[0].at(50, 50))
    m.key("alt", "f4")  # the editor asks only once
    is_off()
    print("ok  a program with unsaved work is waited for")
    m = Machine(DISK, "")
    has_desktop()
    m.start("Editor", "Untitled - Editor")
    m.type("abc")
    menu("Shut down", "Really?")
    menu("Shut down", "Without saving?")
    is_off()
    print("ok  and not, if the user insists")

    # A disk that does not answer any more must not keep the computer on.
    m = Machine(DISK, "init=/bin/sh", "-device", "ide-hd,drive=disk,id=slow", drive="if=none,id=disk")
    m.wait_for("> ", 120)
    m.serial("selftest disk-writer &\r")
    m.until(lambda: m._scene() or m.log.count(b"> ") > 1, "the shell goes on")
    m.command("block_set_io_throttle", id="slow", bps=1, bps_rd=0, bps_wr=0, iops=0, iops_rd=0, iops_wr=0)
    m.serial("exit\r")
    is_off()
    m.wait_for("could not stop its disks", 1)
    print("ok  with a disk that is stuck")

    # Without the firmware's tables
    m = Machine(DISK, "", "-machine", "acpi=off")
    has_desktop()
    assert b"ACPI: not found" in m.log
    restart()
    menu("Shut down", "Really?")
    m.wait_for("You can turn the computer off now.", 120)
    m.screen("build/power-off.ppm")
    assert m.process.poll() is None
    m.command("quit")
    m.end()
    print("ok  without ACPI, restarting works, and the user is told to turn it off")
finally:
    if m and m.process.poll() is None:
        print(m.recent())
        m.command("quit")
