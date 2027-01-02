"""The file system on a disk of its own: large files, times, disks of the older
format, and power cuts, for which QEMU is killed while a program writes.
Run through ./run.sh test. cfs/src/tests.rs cuts the power at every write."""
import calendar, gzip, os, random, re, sys, time
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK = "build/files.img"


def check(condition, what):
    assert condition, f"failed: {what}\n" + m.recent()
    print("ok ", what)


def boot():
    machine = Machine(DISK, "init=/bin/sh")
    machine.wait_for("> ")
    return machine


def run(command, seconds=60):
    """Run a shell command and return what it printed."""
    start = len(m.log)
    m.serial(command + "\necho-end\n")
    done = lambda: m._scene() or b"echo-end: NotFound" in m.log[start:]  # _scene reads what has arrived
    m.until(done, command, seconds)
    return m.log[start:].decode(errors="replace").replace("\r", "").split(command + "\n", 1)[1].split("> echo-end")[0]


def shut_down():
    m.serial("exit\n")
    check(m.end() == 33, "the system stops")


def magic():
    with open(DISK, "rb") as f:
        return f.read(8)


# A disk written by Cerne before it had a journal: see docs/ in it
with open(DISK, "wb") as f, gzip.open("tests/features/cernefs1.img.gz") as old:
    f.write(old.read())
assert magic() == b"CERNEFS1"
m = boot()
check("written by an old Cerne" in run("cat /disk/docs/note"), "an older disk can be read")
check(len(run("ls /disk/docs").strip().split("\n")) == 48, "all of its files are there")
info = run("info /disk/docs/long")
check("size 160003 modified 0 " in info, "times of older files are unknown")
run("mv /disk/docs/long /disk/pattern")
check("exit code" not in run("selftest check-pattern 150000"), "a file from an older disk is intact")
run("write /disk/docs/note changed")
shut_down()
check(magic() == b"CERNEFS2", "the disk was converted")
m = boot()
check("changed" in run("cat /disk/docs/note") and "exit code" not in run("selftest check-pattern 150000"), "and works after a restart")
shut_down()

# A new disk. Without a marker, it is left alone.
with open(DISK, "wb") as f:
    f.write(b"SOMETHING ELSE".ljust(16 << 20, b"\0"))
m = boot()
check("NotFound" in run("ls /disk"), "an unknown disk is not mounted")
shut_down()
check(magic() == b"SOMETHIN", "nor changed")
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT".ljust(16 << 20, b"\0"))
m = boot()
run("write /disk/new some text")
modified = int(re.search(r"modified (\d+)", run("info /disk/new"))[1])
# The machine's clock shows local time.
check(abs(calendar.timegm(time.localtime()) - modified) < 60, "files have the time of their last change")
check("exit code" not in run("selftest write-pattern 7000001", 120), "a file of 7 MB is written")
check("size 7000001 " in run("info /disk/pattern"), "its size is right")
shut_down()
m = boot()
check("exit code" not in run("selftest check-pattern 7000001", 120), "and its contents survive a restart")
run("rm /disk/pattern")

random.seed(2)
saved, cuts = 0, 8
for cut in range(cuts + 1):
    m.serial(f"selftest power {saved}\n")
    m.wait_for("intact after round", 30)
    if cut == cuts:
        break
    m.wait_for(f"saved {saved + 2}.", 60)
    time.sleep(random.random() * 1.5)
    m._scene()
    m.process.kill()
    m.process.wait()
    # Only what was reported before the cut counts.
    saved = max(saved, *map(int, re.findall(rb"saved (\d+)\.", m.log)))
    m = boot()
m.process.kill()
print(f"ok  the disk was intact after each of {cuts} power cuts, {saved} files saved")
print("FILES TEST PASSED")
