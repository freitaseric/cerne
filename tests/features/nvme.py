"""A PC whose only disk is on NVMe, and controllers with limits, several
namespaces and read errors. Run through ./run.sh test nvme."""
import os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from disks import image, none, survives, Shell

NVME = ("-device", "nvme,drive=disk,serial=1")
disk = survives("nvme", *NVME)

small, small_sum = image("nvme-small", 1000)
one, one_sum = image("nvme-one", 700)
large, _ = image("nvme-large", 1024)
bad, _ = image("nvme-bad", 300)
five, five_sum = image("nvme-five", 300)
m = Shell(disk, *NVME,
          # Transfers of at most 8 KiB, and short queues
          *none(small, "small"), "-device", "nvme,drive=small,serial=2,mdts=1,mqes=2",
          "-device", "nvme,id=many,serial=3",
          *none(one, "one"), "-device", "nvme-ns,bus=many,drive=one,nsid=1",
          *none(large, "large"), "-device", "nvme-ns,bus=many,drive=large,nsid=2,logical_block_size=4096,physical_block_size=4096",
          "-drive", f"if=none,id=bad,driver=raw,file.driver=blkdebug,file.image.driver=file,file.image.filename={bad},"
          "file.inject-error.0.event=read_aio,file.inject-error.0.sector=256",
          "-device", "nvme-ns,bus=many,drive=bad,nsid=4",
          *none(five, "five"), "-device", "nvme-ns,bus=many,drive=five,nsid=5", test=" selftest")
m.run("selftest checksum /dev/disk1", small_sum)
m.run("selftest checksum /dev/disk2", one_sum)
m.run("selftest checksum /dev/disk3", "/dev/disk3: Io at 131072")
m.run("selftest checksum /dev/disk4", five_sum)
assert b"namespace 2 is not used" in m.log
assert b"driver nvme (pid" not in m.log, "a driver had to be restarted"
m.exit()
print("ok  limits, namespaces and read errors")
