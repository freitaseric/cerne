"""Starts the system as a PC with UEFI does, without QEMU's -kernel, and uses it.
Run through ./run.sh test uefi."""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(__file__)))
from qemu import Machine

DISK = "build/uefi.img"

with open(DISK, "wb") as f:
    f.write(b"CERNEFMT")
    f.truncate(16 << 20)

m = Machine(DISK, "", uefi=True)
try:
    m.wait_for("ACPI: root pointer at", 120)
    m.start("Terminal")
    print("ok  the firmware starts the desktop")
    m.type("write /disk/a.txt Olá, UEFI!\n")
    m.type("cat /disk/a.txt\n")
    m.type("write /disk/b.txt fim\n")
    m.shut_down()
    print("ok  shutting down")

    m = Machine(DISK, "init=/bin/sh", uefi=True)
    m.wait_for("> ", 120)
    for name, text in {"a.txt": "Olá, UEFI!", "b.txt": "fim"}.items():
        m.serial(f"cat /disk/{name}\r")
        m.wait_for(f"cat /disk/{name}\r\n{text}", 10)
    m.serial("exit\r")
    assert m.end() == 33, "ending the shell"
    print("ok  files are still there after a restart")

    m = Machine(DISK, "x" * 128, uefi=True)
    m.wait_for("Cerne cannot start: cerne/options.txt is too long", 120)
    print("ok  the loader says what is wrong")
finally:
    if m.process.poll() is None:
        m.command("quit")
