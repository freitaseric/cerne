"""Driver processes with device memory, DMA and interrupts by message: the
driver system/edu serves two of QEMU's "edu" devices, and is killed while they
write to memory. Run through ./run.sh test."""
import os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK = "build/drivers.img"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT".ljust(4 << 20, b"\0"))

m = Machine(DISK, "init=/bin/sh selftest", "-device", "edu", "-device", "edu")
try:
    m.wait_for("> ")
    for name in "dev:edu0", "dev:edu1":
        m.serial(f"edu {name}\r")
        for what in ("DMA and interrupts", "requests during a transfer",
                     "memory outlives its owners during a transfer", "crashes during a transfer",
                     "killed 30 times during a transfer"):
            m.wait_for(f"ok  {name}: {what}", 120)
            print("ok ", name, what)
    for how in "asked to panic", "page fault":
        assert how in m.log.decode(errors="replace"), how
    m.serial("cat /sys/devices\r")
    m.wait_for("process edu running")
    m.serial("exit\r")
    assert m.end() == 33, "the system did not end well"
finally:
    print(m.recent())
    if m.process.poll() is None:
        m.command("quit")
