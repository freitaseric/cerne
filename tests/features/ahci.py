"""A PC whose only disk is on SATA (AHCI), and controllers with several disks, a
read error and a CD drive. Run through ./run.sh test ahci."""
import os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from disks import image, none, survives, Shell

AHCI = ("-device", "ich9-ahci,id=sata", "-device", "ide-hd,bus=sata.0,drive=disk")
disk = survives("ahci", *AHCI)

one, one_sum = image("ahci-one", 1000)
five, five_sum = image("ahci-five", 700)
other, other_sum = image("ahci-other", 300)
bad, _ = image("ahci-bad", 300)
disc, disc_sum = image("ahci-disc", 500)
next_disc, next_sum = image("ahci-next-disc", 900)
m = Shell(disk, *AHCI,
          *none(one, "one"), "-device", "ide-hd,bus=sata.1,drive=one",
          "-drive", f"if=none,id=bad,driver=raw,file.driver=blkdebug,file.image.driver=file,file.image.filename={bad},"
          "file.inject-error.0.event=read_aio,file.inject-error.0.sector=256",
          "-device", "ide-hd,bus=sata.2,drive=bad",
          *none(disc, "disc"), "-device", "ide-cd,bus=sata.3,drive=disc,id=cd",
          *none(five, "five"), "-device", "ide-hd,bus=sata.5,drive=five",
          "-device", "ich9-ahci,id=second", *none(other, "other"), "-device", "ide-hd,bus=second.4,drive=other",
          test=" selftest")
# The number of a disk is that of its port, if it is free.
m.run("selftest checksum /dev/disk1", one_sum)
m.run("selftest checksum /dev/disk2", "/dev/disk2: Io at 131072")
m.run("selftest checksum /dev/disk4", other_sum)
m.run("selftest checksum /dev/disk5", five_sum)
m.run("selftest checksum /dev/cdrom", disc_sum)
m.command("blockdev-change-medium", id="cd", filename=os.path.abspath(next_disc), format="raw")
m.run("selftest checksum /dev/cdrom", next_sum)
m.command("eject", id="cd", force=True)
m.run("selftest checksum /dev/cdrom", ": 0 bytes")
assert b"driver ahci (pid" not in m.log, "a driver had to be restarted"
m.exit()
print("ok  several disks, read errors and a CD drive")
