"""Wired network: system/ethernet drives an e1000e on QEMU's own small network,
and another one that shares a cable with the older e1000. Its test mode is the
client. Run through ./run.sh test."""
import os, struct, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK, DUMP = "build/ethernet.img", "build/ethernet.pcap"
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT".ljust(4 << 20, b"\0"))

CARD = ("-netdev", "user,id=n0", "-device", "e1000e,id=card,netdev=n0,mac=52:54:00:00:00:01",
        "-object", f"filter-dump,id=dump,netdev=n0,file={DUMP}")
PAIR = ("-netdev", "hubport,hubid=1,id=n1", "-device", "e1000e,netdev=n1,mac=52:54:00:00:00:02",
        "-netdev", "hubport,hubid=1,id=n2", "-device", "e1000,netdev=n2,mac=52:54:00:00:00:03")


def run(m, command, *results, seconds=60):
    m.serial(f"ethernet {command}\r")
    for result in results:
        m.wait_for(f"ok  {command.split(' ', 1)[1]}: {result}", seconds)


def talk(m):
    run(m, "talk dev:net0", "address [52, 54, 00, 00, 00, 01], 1000 Mbit/s", "ARP", "DHCP", "1000 pings in order")


def sent_frames():
    """What the card has really sent, from QEMU's record"""
    with open(DUMP, "rb") as f:
        data = f.read()
    at, frames = 24, []
    while at + 16 <= len(data):
        size = struct.unpack_from("<I", data, at + 8)[0]
        frames.append(data[at + 16:at + 16 + size])
        at += 16 + size
    return [f for f in frames if f[6:12] == bytes([0x52, 0x54, 0, 0, 0, 1])]


m = Machine(DISK, "init=/bin/sh selftest", *CARD, *PAIR)
try:
    m.wait_for("> ")
    talk(m)
    run(m, "pair dev:net1 dev:net2", "every size", "10000 frames of 60 bytes in order",
        "10000 frames of 1514 bytes in order", "overflow", "clients come and go")
    run(m, "garbage dev:net0", "garbage")
    run(m, "stuck dev:net0", "a stuck card")
    m.serial("ethernet link dev:net0\r")
    for up in False, True:
        m.wait_for(f"dev:net0: ready for link {str(up).lower()}")
        m.command("set_link", name="card", up=up)
    m.wait_for("ok  dev:net0: link down and up")
    run(m, "kill dev:net0", "killed 10 times")
    talk(m)
    m.serial("cat /sys/devices\r")
    m.wait_for("process ethernet running")
    m.serial("exit\r")
    assert m.end() == 33, "the system did not end well"

    print(*(l for l in m.log.decode(errors="replace").splitlines() if l.startswith("ok  ")), sep="\n")

    frames = sent_frames()
    request = bytes.fromhex("ffffffffffff 525400000001 0806 0001 0800 06 04 0001 525400000001 0a00020f 000000000000 0a000202")
    assert frames[0] == request.ljust(60, b"\0"), frames[0].hex()
    sizes = {len(f) for f in frames}
    assert (min(sizes), max(sizes)) == (60, 1514), sizes
    print("ok  the frames on the cable")

    m = Machine(DISK, "init=/bin/sh", *CARD, uefi=True)
    m.wait_for("> ", 120)
    talk(m)
    m.serial("exit\r")
    assert m.end() == 33, "the system did not end well"
    print("ok  started by UEFI")
finally:
    print(m.recent())
    if m.process.poll() is None:
        m.command("quit")
