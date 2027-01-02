"""Keyboard and mouse on a USB controller, in a computer without PS/2: the whole
desktop test, hubs, devices that come and go, and a start by UEFI firmware.
Run through ./run.sh test usb."""
import os, re, subprocess, sys, time
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

# So everything that is typed here must have come through USB.
NO_PS2 = ["-machine", "pc,i8042=off"]
DISK, STICK = "build/usb.img", "build/usb-stick.img"


def new_disk(path):
    with open(path, "wb") as f:
        f.write(b"CERNEFMT")
        f.truncate(16 << 20)


def seen(text, times=1):
    """Wait until the driver has said this so often since the last `forget`."""
    m.until(lambda: m._scene() is not None and m.log.count(text.encode(), start) >= times, f"{text!r} {times} times")


def forget():
    global start
    m._scene()
    start = len(m.log)


def hold(*keys, down=True):
    m._mouse(*({"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": k}}} for k in keys))


def plug(device, **options):
    m.command("device_add", driver=device, bus="xhci.0", **options)


def unplug(name):
    m.command("device_del", id=name)


new_disk("build/usb-desktop.img")
subprocess.run([sys.executable, "tests/desktop.py", "build/usb-desktop.img", "usb", *NO_PS2, "-device", "qemu-xhci",
                "-device", "usb-kbd", "-device", "usb-mouse"], check=True)
print("ok  the desktop test passes with USB only")

new_disk(DISK)
new_disk(STICK)
start = 0
m = Machine(DISK, "", *NO_PS2, "-device", "qemu-xhci,id=xhci", "-device", "usb-hub,id=outer,port=1",
            "-device", "usb-hub,port=1.2", "-device", "usb-kbd,port=1.2.1,id=kbd", "-device", "usb-mouse,port=1.3",
            "-drive", f"if=none,id=stick,format=raw,file={STICK}", "-device", "usb-storage,drive=stick,port=3")
try:
    # The controller counts ports 1 to 4 a second time, for USB 2, as 5 to 8.
    for what in "5: hub", "5.2: hub", "5.2.1: keyboard", "5.3: mouse with wheel", "3: nothing that is supported":
        seen(what)
    m.start("Terminal")
    m.type("write /disk/hub.txt Atrás de dois hubs\n")
    print("ok  devices behind two hubs, next to a USB 3 device without a driver")

    forget()
    m.type("write /disk/repeat.txt ")
    hold("shift", "a")
    time.sleep(1.5)
    unplug("kbd")  # with both keys down
    seen("5.2.1 removed")
    plug("usb-kbd", id="kbd", port="1.1")
    seen("5.1: keyboard")
    time.sleep(1)
    m.type("b\n")
    print("ok  a keyboard is unplugged while its keys are down")

    m.type("write /disk/moved.txt na outra porta\n")
    forget()
    unplug("outer")
    seen(" removed", 4)
    plug("usb-hub", id="outer", port="4")
    plug("usb-mouse", port="4.8")
    plug("usb-kbd", id="kbd", port="4.1")
    for what in "8: hub", "8.8: mouse", "8.1: keyboard":
        seen(what)
    m.press("Calculator")
    m.top("Calculator")
    m.key("alt", "f4")
    m.top("Terminal")
    print("ok  a hub is unplugged with all that is behind it")

    for port in "2", "4.3":
        for ms in range(0, 400, 20):
            plug("usb-kbd", id="brief", port=port)
            time.sleep(ms / 1000)
            unplug("brief")
    forget()
    plug("usb-kbd", id="last", port="4.3")
    seen("8.3: keyboard")
    m.type("write /disk/storm.txt calmaria\n")
    print("ok  devices are unplugged at any moment while they are set up")

    forget()
    m.type("kill usb")
    hold("shift", "ret")
    m.wait_for("ended with code 512")
    for what in "8: hub", "8.8: mouse", "8.1: keyboard", "8.3: keyboard":
        seen(what)
    m.type("write /disk/killed.txt teclas soltas\n")
    time.sleep(0.5)
    print("ok  the driver is killed while a key is down")
    m.shut_down()

    m = Machine(DISK, "", *NO_PS2, "-device", "nec-usb-xhci", "-device", "usb-kbd", "-device", "usb-mouse", uefi=True)
    m.wait_for("mouse with wheel", 120)
    m.start("Terminal")
    m.type("write /disk/uefi.txt Depois do firmware\n")
    time.sleep(0.5)
    m.shut_down()
    print("ok  the controller is taken over from UEFI firmware")

    m = Machine(DISK, "init=/bin/sh")
    m.wait_for("> ")
    for name, text in {"hub": "Atrás de dois hubs", "moved": "na outra porta", "storm": "calmaria",
                       "killed": "teclas soltas", "uefi": "Depois do firmware"}.items():
        m.serial(f"cat /disk/{name}.txt\r")
        m.wait_for(f"cat /disk/{name}.txt\r\n{text}", 10)
    m.serial("cat /disk/repeat.txt\r")
    m.until(lambda: m._scene() is not None and re.search(rb"repeat.txt\r\n(A+)b", m.log), "the keys that repeated")
    repeated = len(re.search(rb"repeat.txt\r\n(A+)b", m.log)[1])
    # Once at the start, and after half a second about 11 times a second
    assert 5 <= repeated <= 20, f"{repeated} times"
    print(f"ok  what was typed has arrived, and a key repeated {repeated} times")
    m.serial("exit\r")
    assert m.end() == 33, "the system did not end well"
finally:
    if m.process.poll() is None:
        print(m.recent())
        m.command("quit")
