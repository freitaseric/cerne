"""What the tests of disk drivers have in common."""
import os, random, zlib
from qemu import Machine


def image(name, kib):
    """A disk full of noise: its path, and what `selftest checksum` says of it"""
    path, data = f"build/{name}.img", random.Random(name).randbytes(kib << 10)
    with open(path, "wb") as f:
        f.write(data)
    return path, f"{len(data)} bytes, checksum {zlib.adler32(data):08x}"


def none(path, id):
    """Options for an image that a -device is going to use"""
    return "-drive", f"file={path},format=raw,if=none,id={id}"


class Shell(Machine):
    """The system with only a shell, and its disk not on the IDE controller"""
    def __init__(self, disk, *devices, test="", **more):
        super().__init__(disk, "init=/bin/sh" + test, *devices, drive="if=none,id=disk", **more)
        self.wait_for("> ", 120)

    def run(self, command, expect, seconds=20):
        """Returns the log since the command was typed."""
        start = len(self.log)
        self.serial(command + "\r")
        self.wait_for(expect, seconds, start)
        return self.log[start:].decode(errors="replace")

    def exit(self):
        self.serial("exit\r")
        assert self.end() == 33, "the system did not end well"


def survives(driver, *devices):
    """The whole self-test twice and then UEFI, all with the same disk."""
    disk = f"build/{driver}.img"
    with open(disk, "wb") as f:
        f.write(b"CERNEFMT")
        f.truncate(16 << 20)
    for boot in 1, 2:
        m = Machine(disk, "init=/bin/selftest selftest", *devices, drive="if=none,id=disk")
        m.wait_for(f"boot count on this disk: {boot}", 200)
        assert m.end() == 33, "the self-test"
        print("ok  self-test, boot", boot)

    # The firmware looks for something to start on this disk, too.
    m = Shell(disk, *devices, uefi=True)
    m.run("cat /sys/devices", f"process {driver} running")
    log = m.run("selftest disk-stress", "ends of the disk driver", 120)
    assert f"driver {driver}" in log and "died during a request" in log, "no kill during a request"
    m.exit()
    print("ok  after UEFI firmware, and with the driver killed while files are written")
    return disk
