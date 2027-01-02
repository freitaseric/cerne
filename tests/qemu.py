"""Control a QEMU machine: keys, mouse, screenshots and the serial log.

With `trace` on its command line, which Machine adds, the desktop describes what
it shows in the log. So tests refer to windows and buttons by name."""
import atexit, json, os, re, select, signal, subprocess, tempfile, time


def too_long(*_):
    raise AssertionError("the test took too long")


signal.signal(signal.SIGALRM, too_long)
signal.alarm(int(os.environ.get("TEST_SECONDS", 300)))

# Brazilian ABNT2 layout: character -> QEMU key names
PLAIN = {" ": "spc", "\t": "tab", "\n": "ret", "-": "minus", "=": "equal", ",": "comma", ".": "dot", ";": "slash",
         "/": "ro", "'": "grave_accent", "[": "bracket_right", "]": "backslash", "ç": "semicolon", "\\": "less"}
SHIFTED = {"!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "&": "7", "*": "8", "(": "9", ")": "0", "_": "minus",
           "+": "equal", ":": "slash", "?": "ro", "<": "comma", ">": "dot", '"': "grave_accent"}
ACCENT = {"á": ("bracket_left", "a"), "é": ("bracket_left", "e"), "í": ("bracket_left", "i"),
          "ó": ("bracket_left", "o"), "ã": ("apostrophe", "a"), "õ": ("apostrophe", "o")}


ACTIVE_BAR = "e4e0d8"  # title bar of the window that has the keyboard


class Window:
    """The program's part of a window, without title bar"""
    def __init__(self, x, y, w, h, title):
        self.x, self.y, self.w, self.h, self.title = int(x), int(y), int(w), int(h), title

    def at(self, x, y):
        """A position on the screen, from one inside the window"""
        return self.x + x, self.y + y


class Machine:
    def __init__(self, disk, options, *extra, uefi=False, drive="if=ide", files=()):
        """With None for the options, the machine starts from its disks."""
        # Named pipes rather than a socket, which some sandboxes forbid
        self.pipe, self.log = os.path.join(tempfile.mkdtemp(), "qmp"), b""
        for end in ("in", "out"):
            os.mkfifo(f"{self.pipe}.{end}")
        self.process = subprocess.Popen(
            ["./run.sh", *(["_firmware", disk] if options is None else ["_uefi" if uefi else "_qemu", disk, options + " trace"]),
             *extra, "-display", "none", "-serial", "stdio",
             "-chardev", f"pipe,id=qmp,path={self.pipe}", "-mon", "chardev=qmp,mode=control"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, pass_fds=files, env=os.environ | {"DRIVE": drive})
        atexit.register(self.process.kill)
        # Opened for both directions, so that this does not wait for QEMU
        self.qmp = os.open(f"{self.pipe}.in", os.O_RDWR)
        self.answers, self.answer = os.open(f"{self.pipe}.out", os.O_RDWR), b""
        self._line()
        self.command("qmp_capabilities")

    def _line(self):
        while b"\n" not in self.answer:
            if select.select([self.answers], [], [], 0.1)[0]:
                self.answer += os.read(self.answers, 65536)
            else:
                assert self.process.poll() is None, "QEMU is not running"
        line, self.answer = self.answer.split(b"\n", 1)
        return line

    def command(self, name, /, **arguments):
        os.write(self.qmp, json.dumps({"execute": name, "arguments": arguments}).encode() + b"\n")
        while True:
            answer = json.loads(self._line())
            if "event" not in answer:
                assert "error" not in answer, answer
                return answer["return"]

    def wait_for(self, text, seconds=60, start=0):
        """Wait until the serial log contains `text`, at `start` or later."""
        end = time.time() + seconds
        while self.log.find(text.encode(), start) < 0:
            ready, _, _ = select.select([self.process.stdout], [], [], max(0, end - time.time()))
            data = os.read(self.process.stdout.fileno(), 65536) if ready else b""
            if not data:
                raise AssertionError(f"no {text!r} in the log:\n" + self.recent())
            self.log += data

    def recent(self):
        """The end of the log, without what the desktop says about itself"""
        return re.sub(r"(scene:|input )[^\n]*\n", "", self.log.decode(errors="replace"))[-2000:] + f"\n{self._scene()}"

    def _read(self, seconds=0):
        """Add to the log what has arrived, after waiting for it for so long."""
        while select.select([self.process.stdout], [], [], seconds)[0]:
            data = os.read(self.process.stdout.fileno(), 65536)
            if not data:
                break
            self.log += data
            seconds = 0

    def _inputs(self):
        """How many events of keyboard and mouse the desktop has seen"""
        self._read()
        seen = re.findall(rb"input (\d+)\r?\n", self.log[-65536:])
        return int(seen[-1]) if seen else 0

    def _input(self, count, name, **arguments):
        """Send input, and wait until the desktop has seen so many events. A busy
        computer can take a while for it, and what comes meanwhile may be lost."""
        before, end = self._inputs(), time.time() + 2
        self.command(name, **arguments)
        # Not for ever: the driver or the desktop may just have been killed.
        while before <= self._inputs() < before + count and time.time() < end:
            self._read(0.05)

    def _scene(self):
        """The desktop's latest description of itself: lists of fields"""
        self._read()
        whole = re.findall(rb"scene:\t([^\r\n]*)\tend\r?\n", self.log[-65536:])
        items = [item.split(" ", 5) for item in whole[-1].decode(errors="replace").split("\t")] if whole else []
        return items if all(len(item) == 6 for item in items) else []

    def windows(self):
        """Bottom to top; the last one has the keyboard"""
        return [Window(*item[1:]) for item in self._scene() if item[0] == "window"]

    def until(self, condition, what, seconds=15):
        """Wait for a condition and return its value."""
        end = time.time() + seconds
        while True:
            value = condition()
            if value:
                return value
            if time.time() > end or self.process.poll() is not None:
                if self.process.poll() is None:
                    self.screen("build/failure.ppm")
                raise AssertionError(f"failed: {what}; see build/failure.ppm\n"
                                     + self.recent())
            time.sleep(0.05)

    def top(self, title, seconds=15):
        """Wait until the window with this title has the keyboard."""
        def found():
            all = self.windows()
            return all and all[-1].title == title and all[-1]
        return self.until(found, f"a window {title!r} on top", seconds)

    def names(self, kind):
        """What the desktop shows of a kind: "button", "open" (programs in the
        Dock), "minimized" (windows), "chosen" and "disabled" (menu items)"""
        return [i[5] for i in self._scene() if i[0] == kind]

    def place(self, name):
        """The middle of a button of the desktop, or of an item of its menu"""
        def found():
            return next((i for i in self._scene() if i[0] == "button" and i[5] == name), None)
        _, x, y, w, h, _ = self.until(found, f"a button {name!r}")
        return int(x) + int(w) // 2, int(y) + int(h) // 2

    def press(self, name, button="left"):
        self.click(*self.place(name), button)

    def start(self, name, title=None):
        """Start a program from the Dock and wait for its window."""
        self.press(name)
        return self.top(title or name)

    def close_all(self):
        """Close every window."""
        for _ in range(20):
            left = len(self.windows())
            if left == 0:
                return
            self.key("alt", "f4")
            self.until(lambda: len(self.windows()) < left, "a window closes")

    def shut_down(self):
        for name in ("menu Cerne", "Shut down", "Really?"):
            self.press(name)
        assert self.end() == 33, "shutting down"

    def serial(self, text):
        self.process.stdin.write(text.encode())
        self.process.stdin.flush()

    def key(self, *keys):
        """Press keys together, such as key("ctrl", "s")."""
        keys = [{"type": "qcode", "data": k} for k in keys]
        self._input(2 * len(keys), "send-key", keys=keys, **{"hold-time": 20})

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
        self._input(1, "input-send-event", events=list(events))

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

    def button(self, down, button="left"):
        self._mouse({"type": "btn", "data": {"button": button, "down": down}})

    def click(self, x, y, button="left"):
        self.move(x, y)
        self.button(True, button)
        self.button(False, button)
        time.sleep(0.2)

    def double_click(self, x, y):
        self.move(x, y)
        for down in True, False, True, False:  # without a pause: there is a time limit
            self.button(down)
        time.sleep(0.2)

    def drag(self, x, y, dx, dy):
        self.move(x, y)
        self.button(True)
        self._step(dx, dy)
        self.button(False)
        time.sleep(0.2)

    def screen(self, path=None):
        """(width, pixels as RGB bytes)"""
        path = path or self.pipe + ".ppm"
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
