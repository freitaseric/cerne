"""TCP/IP: system/net on a network that this file imitates, for DHCP and names;
on QEMU's own one, for TCP with a program on this computer while the driver is
killed; and without a card. Its test mode is the client. Run through ./run.sh
test. Nothing here listens on a port or needs the internet."""
import os, socket, struct, sys, tempfile, threading
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK, MIB = "build/net.img", 4
with open(DISK, "wb") as f:
    f.write(b"CERNEFMT".ljust(4 << 20, b"\0"))


def run(m, command, *results):
    """Run a command until the shell asks for the next one. `m.log` ends with its
    question, before and after."""
    at = len(m.log)
    m.serial(command + "\r")
    m.wait_for("\n> ", 120, at)
    output = m.log[at:].decode(errors="replace")
    for result in results:
        assert f"ok  {result}" in output, f"no {result!r}:\n{output}"


def finish(m):
    m.serial("exit\r")
    assert m.end() == 33, "the system did not end well"
    print(*(l for l in m.log.decode(errors="replace").splitlines() if l.startswith("ok  ")), sep="\n")


# --- A network of our own: a router that knows a few names

ROUTER, GUEST = bytes([192, 168, 7, 1]), bytes([192, 168, 7, 42])
ROUTER_MAC, CARD_MAC = bytes([2, 0, 0, 0, 0, 1]), bytes([0x52, 0x54, 0, 0, 0, 9])


def checksum(data):
    data += b"\0" * (len(data) % 2)
    total = sum(struct.unpack(f">{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return struct.pack(">H", ~total & 0xFFFF)


class Router(threading.Thread):
    def __init__(self, cable):
        super().__init__(daemon=True)
        self.cable, self.seen, self.refuse = cable, [], True

    def run(self):
        while True:
            f = self.cable.recv(4096)
            if f[12:14] == b"\x08\x06":
                self.arp(f)
            elif f[23] == 17:
                self.udp(f[26:30], *struct.unpack(">HH", f[34:38]), f[42:])
            elif f[23] == 1 and f[34] == 8:
                echo = f[34:14 + struct.unpack(">H", f[16:18])[0]]
                echo = b"\0\0\0\0" + echo[4:]
                self.send(1, echo[:2] + checksum(echo) + echo[4:])

    def frame(self, kind, data):
        self.cable.send((CARD_MAC + ROUTER_MAC + kind + data).ljust(60, b"\0"))

    def send(self, protocol, data):
        head = struct.pack(">BBHHHBBH4s4s", 0x45, 0, 20 + len(data), 1, 0, 64, protocol, 0, ROUTER, GUEST)
        self.frame(b"\x08\0", head[:10] + checksum(head) + head[12:] + data)

    def arp(self, f):
        if f[20:22] == b"\0\x01" and f[38:42] == ROUTER:
            self.seen.append("arp")
            self.frame(b"\x08\x06", f[14:20] + b"\0\x02" + ROUTER_MAC + ROUTER + f[22:32])

    def udp(self, sender, source, port, data):
        if port == 67:
            answer = self.dhcp(data)
        elif port == 53:
            assert sender == GUEST, sender
            answer = self.dns(source, data)
        else:
            return
        if answer:
            # Without a checksum, which is allowed
            self.send(17, struct.pack(">HHHH", port, source, 8 + len(answer), 0) + answer)

    def dhcp(self, data):
        options, at = {}, 240
        while data[at] != 255:
            options[data[at]] = data[at + 2:at + 2 + data[at + 1]]
            at += 2 + data[at + 1]
        kind = options[53][0]
        self.seen.append({1: "discover", 3: "request"}.get(kind, kind))
        if kind == 1:
            kind = 2
        elif self.refuse:  # the first time, to see it start again
            kind, self.refuse = 6, False
        else:
            assert options[50] == GUEST and options[54] == ROUTER, options
            kind = 5
        head = b"\x02" + data[1:16] + (GUEST if kind != 6 else bytes(4)) + data[20:240]
        more = bytes([1, 4, 255, 255, 255, 0, 3, 4, *ROUTER, 6, 4, *ROUTER, 51, 4, 0, 0, 14, 16]) if kind != 6 else b""
        return head + bytes([53, 1, kind, 54, 4, *ROUTER]) + more + b"\xff"

    def dns(self, source, data):
        end = data.index(b"\0", 12)
        labels, at = [], 12
        while at < end:
            labels.append(data[at + 1:at + 1 + data[at]].decode())
            at += 1 + data[at]
        name = ".".join(labels)
        self.seen.append((name, source, data[:2]))
        question = data[12:end + 5]
        if name == "silent.test":
            return None
        if name == "missing.test":
            return data[:2] + b"\x81\x83\0\x01\0\0\0\0\0\0" + question
        # First one with a wrong number, as from someone who guesses
        forged = bytes([data[0] ^ 1, data[1]]) + b"\x81\x80\0\x01\0\x01\0\0\0\0" + question
        answer = b"\xc0\x0c\0\x01\0\x01\0\0\0\x3c\0\x04"
        forged += answer + bytes([6, 6, 6, 6])
        self.send(17, struct.pack(">HHHH", 53, source, 8 + len(forged), 0) + forged)
        # An alias, and the addresses of what it stands for
        alias = b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x06\x03www\xc0\x12"
        real = b"\x03www\xc0\x12\0\x01\0\x01\0\0\0\x3c\0\x04"
        return data[:2] + b"\x81\x80\0\x01\0\x03\0\0\0\0" + question + alias + real + bytes([192, 168, 7, 80]) \
            + real + bytes([192, 168, 7, 81])


def own_network():
    ours, qemus = socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM)
    for s in ours, qemus:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1 << 18)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 18)
    os.set_inheritable(qemus.fileno(), True)
    router = Router(ours)
    router.start()
    m = Machine(DISK, "init=/bin/sh", "-netdev", f"socket,id=n0,fd={qemus.fileno()}",
                "-device", "e1000e,netdev=n0,mac=52:54:00:00:00:09", files=[qemus.fileno()])
    m.wait_for("> ")
    run(m, "net &")
    run(m, "net names", "address 192.168.7.42 mask 255.255.255.0 gateway 192.168.7.1 dns 192.168.7.1 speed 1000",
        "cerne.test: Ok([192.168.7.80, 192.168.7.81])", "CERNE.test: Ok([192.168.7.80, 192.168.7.81])",
        "missing.test: Err(NotFound)", "silent.test: Err(TimedOut)", "10.1.2.3: Ok([10.1.2.3])", "ping")
    finish(m)
    seen = router.seen
    assert [s for s in seen if isinstance(s, str) and s != "arp"] == ["discover", "request"] * 2, seen
    asked = [s for s in seen if isinstance(s, tuple)]
    names = [s[0] for s in asked]
    assert names.count("cerne.test") == 1, f"not remembered: {names}"
    assert names.count("silent.test") > 1, f"not asked again: {names}"
    assert len({s[1] for s in asked}) > 1 and len({s[2] for s in asked}) > 1, f"predictable: {asked}"
    print("ok  what the router has seen")


# --- QEMU's network, with a program on this computer at 10.0.2.100

def pattern(direction, size):
    return bytes((i * 7 + i // 251 * 13 + i // 65521 + direction * 91) & 255 for i in range(size))


def other_side(path):
    """Like a server, but QEMU hands over the connection as two named pipes."""
    # Opened for both directions, so that this does not wait for QEMU
    take, give = (open(f"{path}.{end}", "r+b", buffering=0) for end in ("out", "in"))

    def read(size):
        data = bytearray()
        while len(data) < size:
            data += take.read(min(size - len(data), 1 << 16))
        return bytes(data)

    def write(data):
        while data:
            data = data[give.write(data):]

    def serve():
        down, up = pattern(1, MIB << 20), pattern(0, MIB << 20)
        while True:
            sizes = struct.unpack("<QQ", read(16))
            sender = threading.Thread(target=write, args=(down[:sizes[0]],), daemon=True)
            sender.start()
            good = read(sizes[1]) == up[:sizes[1]]
            sender.join()
            write(b"y" if good else b"n")
    threading.Thread(target=serve, daemon=True).start()


def with_host():
    path = os.path.join(tempfile.mkdtemp(), "tcp")
    for end in "in", "out":
        os.mkfifo(f"{path}.{end}")
    other_side(path)
    m = Machine(DISK, "init=/bin/sh", "-chardev", f"pipe,id=tcp,path={path}", "-netdev",
                "user,id=n0,restrict=on,guestfwd=tcp:10.0.2.100:80-chardev:tcp", "-device", "e1000e,netdev=n0")
    m.wait_for("> ")
    size = MIB << 20
    run(m, "net &")
    run(m, f"net host {MIB}", f"{size} bytes down, 0 up", f"0 bytes down, {size} up",
        f"{size} bytes down, {size} up, driver killed 4 times")
    finish(m)


def without_card():
    # Without a screen either, init starts a shell next to the server.
    m = Machine(DISK, "", "-nic", "none", "-vga", "none")
    m.wait_for("> ")
    run(m, "net offline", "offline")
    run(m, "net loopback", "loopback", "datagrams and limits", "nonsense", "programs that do not read, or end")
    run(m, "net again", "the server was started again")
    run(m, "net offline", "offline")
    finish(m)


for part in own_network, with_host, without_card:
    print(f"--- {part.__name__}")
    part()
