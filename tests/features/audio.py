"""What programs play on a sound card, as QEMU records it: tones, volumes, rates,
pauses, and programs and drivers that are killed. system/audio/src/test.rs plays,
and this compares each sample with what it should be. Run through ./run.sh test."""
import array, math, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from qemu import Machine

DISK, WAV = "build/audio.img", "build/audio.wav"
# The machine's clock counts instructions instead of looking at ours. So the sound
# is complete however busy this computer is, and does not take its real time.
CLOCK = ("-icount", "shift=3,sleep=off")
FADE = 512
PART = 2400  # 50 ms: whole periods of all the tones here


def boot(*devices, **options):
    with open(DISK, "wb") as f:
        f.write(b"CERNEFMT")
        f.truncate(4 << 20)
    m = Machine(DISK, "init=/bin/sh", *CLOCK, *devices, **options)
    m.wait_for("> ", 120)
    return m


def run(m, command, *expected):
    m.serial(f"{command}\r")
    for what in expected:
        m.wait_for(f"ok  {what}", 300)  # the clock of the machine stops while it has to wait for ours
        print("ok ", what)


def end(m):
    m.serial("exit\r")
    assert m.end() == 33, "the system did not end well"


def record(path):
    return "-audiodev", f"wav,id=a,path={path},out.frequency=48000"


def load(path):
    """Left and right samples, without the header"""
    with open(path, "rb") as f:
        data = f.read()[44:]
    samples = array.array("h", data[:len(data) // 4 * 4])
    return samples[::2], samples[1::2]


def parts(channel):
    """What follows each mark, by its number, without the silence around it"""
    found, at = [], 0
    while at + 1000 < len(channel):
        v, begin = channel[at], at
        if v > 20000 and v % 100 == 0 and all(s == v for s in channel[at:at + 1000]):
            while channel[at] == v:
                at += 1
            # Around it, the mark fades. It may have begun up to a step earlier.
            found.append(((v - 20000) // 100, begin - FADE - 100, at + FADE))
        at += 100
    ends = [f[1] for f in found[1:]] + [len(channel)]
    out = {}
    for (n, _, start), end in zip(found, ends):
        used = [i for i in range(start, end) if channel[i]]
        out[n] = channel[used[0]:used[-1] + 1]
    return out


def ideal(hz, amplitude, n):
    return amplitude * math.sin(2 * math.pi * hz * n / 48000 + 0.3)


def same(samples, hz, amplitude, first=0, what=""):
    """Is this exactly the tone, from its sample number `first` on?"""
    for i, s in enumerate(samples):
        want = ideal(hz, amplitude, first + i)
        assert abs(s - want) <= 1.5, f"{what}: {s} instead of {want:.0f} at {first + i}"


def fit(samples, *tones):
    """The amplitude of each tone in it, and the largest difference from their sum"""
    n = len(samples)
    assert n and n % PART == 0
    waves, sizes = [], []
    for hz in tones:
        w = 2 * math.pi * hz / 48000
        a = 2 / n * sum(s * math.sin(w * i) for i, s in enumerate(samples))
        b = 2 / n * sum(s * math.cos(w * i) for i, s in enumerate(samples))
        waves.append((w, a, b))
        sizes.append(math.hypot(a, b))
    rest = max(abs(s - sum(a * math.sin(w * i) + b * math.cos(w * i) for w, a, b in waves)) for i, s in enumerate(samples))
    return *sizes, rest


def near(values, wanted, tolerance):
    assert all(abs(v - w) <= t for v, w, t in zip(values, wanted, tolerance)), f"{values} instead of {wanted}"


def no_clicks(samples, *tones):
    """Never a larger step than these (Hz, amplitude) make together, and a fade"""
    limit = sum(a * (2 * math.pi * hz / 48000 + 2 / FADE) for hz, a in tones) + 3
    worst = max(abs(b - a) for a, b in zip(samples, samples[1:]))
    assert worst <= limit, f"a step of {worst}, more than {limit:.0f}"


def check_tones(path):
    for channel, hz in zip(load(path), (440, 1000)):
        tone = parts(channel)[1]
        assert abs(len(tone) - 72000) < 5, len(tone)
        same(tone[FADE:-FADE], hz, 10000, FADE + 72000 - len(tone), "tone")
        no_clicks(tone, (hz, 10000))


def check(path):
    check_tones(path)
    left, right = load(path)
    all = parts(left)
    # Except for the tones, everything has one channel, which goes to both sides.
    assert parts(right)[2] == all[2]

    both = all[2]
    middle = len(both) // 2
    near(fit(both[middle:middle + 4 * PART], 440, 1000), (8000, 8000, 0), (2, 2, 3))
    no_clicks(both, (440, 8000), (1000, 8000))
    print("ok  two programs are added up")

    volumes = all[3]
    for n, wanted in enumerate((16000, 2000, 2000, 0, 16000)):
        at = n * 14400 + 5000  # the change is heard within 64 ms, and a fade
        near(fit(volumes[at:at + 3 * PART], 440), (wanted, 0), (3, 2))
    no_clicks(volumes, (440, 16000))
    print("ok  volumes are right and change without clicks")

    for n, rate in (4, 44100), (5, 22050), (6, 96000):
        tone = all[n]
        assert abs(len(tone) - 24000) < 5, len(tone)
        size, rest = fit(tone[4800:4800 + 6 * PART], 1000)
        near((size, rest), (10000, 0), (5, 4))
        no_clicks(tone, (1000, 10000))
        print(f"ok  from {rate} Hz: amplitude {size:.1f} of 10000, nowhere more than {rest:.1f} off")

    # No sample is lost or repeated by the pause.
    paused = all[7]
    silence = next(i for i in range(len(paused)) if not any(paused[i:i + 1000]))
    again = next(i for i in range(silence, len(paused)) if paused[i])
    assert 0.1 < (again - silence) / 48000 < 0.5, (again - silence) / 48000
    same(paused[FADE:silence - FADE], 440, 10000, FADE, "before the pause")
    left_over = len(paused) - again
    assert abs(silence + left_over - 28800) < 5, silence + left_over
    same(paused[again + FADE:-FADE], 440, 10000, 28800 - left_over + FADE, "after the pause")
    no_clicks(paused, (440, 10000))
    print("ok  a pause")

    moved = all[8]
    same(moved[FADE:9000], 440, 10000, FADE, "before the jump")
    same(moved[FADE - 14400:-FADE], 1000, 10000, FADE, "after the jump")
    assert len(moved) < 9600 + 14400 + 9600, len(moved)
    no_clicks(moved, (1000, 10000))
    print("ok  a jump to another place")

    left_alone = all[9]
    near(fit(left_alone[9600:9600 + 2 * PART], 440, 1000), (8000, 8000, 0), (2, 2, 3))
    same(left_alone[-16800:-FADE], 1000, 8000, 43200 - 16800, "the survivor")
    no_clicks(left_alone, (440, 8000), (1000, 8000))
    print("ok  nobody hears that another program was killed")

    same(all[10][FADE:43200 - FADE], 1000, 8000, FADE, "next to garbage")
    assert not any(all[10][43200:43400])
    print("ok  nor that one sends garbage")

    # After this part there is a mark of half the volume, and then the driver is
    # killed in the middle of a tone.
    wanted = 32000 * 0.99 ** 3 / 8
    last = left[-int(2.2 * 48000):]
    steps = range(0, len(last) - PART, PART // 4)
    good = [at for at in steps if abs(fit(last[at:at + PART], 1000)[0] - wanted) < 3 and fit(last[at:at + PART], 1000)[1] < 3]
    breaks = [b - a for a, b in zip(good, good[1:]) if b - a > PART // 4]
    assert len(good) > 15 and len(breaks) == 1 and breaks[0] < 0.25 * 48000, (len(good), breaks)
    print(f"ok  a dead driver is noticed for less than {breaks[0] / 48:.0f} ms, and the volume stays")


m = None
try:
    m = boot("-device", "intel-hda", "-device", "hda-duplex,audiodev=a", *record(WAV))
    run(m, "audio test", "tones", "two programs", "volumes", "rates", "pause and position", "a program is killed",
        "too much and garbage", "the driver is killed: back after", "idle; a sound takes")
    m.wait_for("audio: (0, 0)")  # never too late
    print(m.recent())
    end(m)
    check(WAV)

    # A card without a codec comes first.
    m = boot("-device", "intel-hda", "-device", "ich9-intel-hda,id=hda", "-device", "hda-output,bus=hda.0,audiodev=a",
             *record("build/audio-uefi.wav"), uefi=True)
    run(m, "audio short", "tones")
    m.wait_for("audio: (0, 0)")
    end(m)
    check_tones("build/audio-uefi.wav")
    print("ok  another card, after UEFI firmware")

    m = boot("-device", "intel-hda")
    run(m, "audio none", "no sound")
    end(m)
finally:
    if m and m.process.poll() is None:
        print(m.recent())
        m.command("quit")
