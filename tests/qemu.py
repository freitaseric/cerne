"""Control a QEMU machine: keys, mouse, screenshots and the serial log."""
import json, os, select, socket, subprocess, tempfile, time

# Brazilian ABNT2 layout: character -> QEMU key names
PLAIN = {" ": "spc", "\t": "tab", "\n": "ret", "-": "minus", "=": "equal", ",": "comma", ".": "dot", ";": "slash",
         "/": "ro", "'": "grave_accent", "[": "bracket_right", "]": "backslash", "ç": "semicolon", "\\": "less"}
SHIFTED = {"!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "&": "7", "*": "8", "(": "9", ")": "0", "_": "minus",
           "+": "equal", ":": "slash", "?": "ro", "<": "comma", ">": "dot", '"': "grave_accent"}
ACCENT = {"á": ("bracket_left", "a"), "é": ("bracket_left", "e"), "í": ("bracket_left", "i"),
          "ó": ("bracket_left", "o"), "ã": ("apostrophe", "a"), "õ": ("apostrophe", "o")}


class Machine:
    def __init__(self, disk, options):
        folder = tempfile.mkdtemp()
        self.socket, self.log = os.path.join(folder, "qmp"), b""
        self.process = subprocess.Popen(
            ["./run.sh", "_qemu", disk, options, "-display", "none", "-serial", "stdio",
             "-qmp", f"unix:{self.socket},server=on,wait=off"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        while True:
            try:
                self.qmp = socket.socket(socket.AF_UNIX)
                self.qmp.connect(self.socket)
                break
            except OSError:
                assert self.process.poll() is None, "QEMU did not start"
                time.sleep(0.05)
        self.lines = self.qmp.makefile("r")
        self.lines.readline()
        self.command("qmp_capabilities")

    def command(self, name, **arguments):
        self.qmp.sendall(json.dumps({"execute": name, "arguments": arguments}).encode() + b"\n")
        while True:
            answer = json.loads(self.lines.readline())
            if "event" not in answer:
                assert "error" not in answer, answer
                return answer["return"]

    def wait_for(self, text, seconds=60):
        """Wait until the serial log contains `text`."""
        end = time.time() + seconds
        while text.encode() not in self.log:
            ready, _, _ = select.select([self.process.stdout], [], [], max(0, end - time.time()))
            data = os.read(self.process.stdout.fileno(), 65536) if ready else b""
            if not data:
                raise AssertionError(f"no {text!r} in the log:\n" + self.log.decode(errors="replace"))
            self.log += data

    def serial(self, text):
        self.process.stdin.write(text.encode())
        self.process.stdin.flush()

    def key(self, *keys):
        """Press keys together, such as key("ctrl", "s")."""
        self.command("send-key", keys=[{"type": "qcode", "data": k} for k in keys], **{"hold-time": 20})
        time.sleep(0.045)

    def type(self, text):
        for c in text:
            if c in SHIFTED:
                self.key("shift", SHIFTED[c])
                continue
            upper, c = c.isupper(), c.lower()
            if c in ACCENT:
                accent, c = ACCENT[c]
                self.key(accent)
            name = PLAIN.get(c, c)
            self.key(*(["shift", name] if upper else [name]))

    def _mouse(self, *events):
        self.command("input-send-event", events=list(events))
        time.sleep(0.02)

    def _step(self, dx, dy):
        self._mouse(*({"type": "rel", "data": {"axis": a, "value": v}} for a, v in (("x", dx), ("y", dy))))

    def move(self, x, y):
        """Put the pointer at a screen position, by way of the corner."""
        for _ in range(12):
            self._step(-100, -100)
        while x > 0 or y > 0:
            dx, dy = min(x, 100), min(y, 100)
            self._step(dx, dy)
            x, y = x - dx, y - dy

    def button(self, down):
        self._mouse({"type": "btn", "data": {"button": "left", "down": down}})

    def click(self, x, y):
        self.move(x, y)
        self.button(True)
        self.button(False)
        time.sleep(0.2)

    def drag(self, x, y, dx, dy):
        self.move(x, y)
        self.button(True)
        self._step(dx, dy)
        self.button(False)
        time.sleep(0.2)

    def screen(self, path=None):
        """(width, pixels as RGB bytes)"""
        path = path or self.socket + ".ppm"
        self.command("screendump", filename=os.path.abspath(path))
        with open(path, "rb") as f:
            data = f.read()
        _, size, _, pixels = data.split(b"\n", 3)
        return int(size.split()[0]), pixels

    def pixel(self, x, y):
        width, pixels = self.screen()
        return pixels[(y * width + x) * 3:][:3].hex()

    def end(self, seconds=20):
        """Wait for the machine to stop; returns its exit status."""
        return self.process.wait(seconds)

    def insert(self, iso):
        """Change the disc in the CD drive; None takes it out."""
        if iso:
            self.command("blockdev-change-medium", device="ide1-cd0", filename=os.path.abspath(iso), format="raw")
        else:
            self.command("eject", device="ide1-cd0", force=True)
