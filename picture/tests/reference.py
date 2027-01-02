#!/usr/bin/env python3
"""PNG files to compare with, made and read without the library.

reference.py write FILE   all kinds of files, each with the pixels it stands for
reference.py read FILE    the pixels of a file as 0xAARRGGBB, big endian, after
                          its width and height
"""
import random
import struct
import sys
import zlib

SAMPLES = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}
DEPTHS = {0: [1, 2, 4, 8, 16], 2: [8, 16], 3: [1, 2, 4, 8], 4: [8, 16], 6: [8, 16]}
PASSES = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]


def chunk(name, data):
    return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))


def paeth(a, b, c):
    p = a + b - c
    return min((abs(p - a), 0, a), (abs(p - b), 1, b), (abs(p - c), 2, c))[2]


def expected(filter, a, b, c):
    return [0, a, b, (a + b) // 2, paeth(a, b, c)][filter]


def pack(row, depth):
    """Samples of a row to bytes"""
    if depth == 16:
        return b"".join(struct.pack(">H", s) for s in row)
    bits = "".join(format(s, f"0{depth}b") for s in row)
    bits += "0" * (-len(bits) % 8)
    return bytes(int(bits[i:i + 8], 2) for i in range(0, len(bits), 8))


def filtered(rows, back, rng):
    """Each row with one of the filters. All of them are used in turn."""
    out, above = b"", None
    for row in rows:
        above = above or bytes(len(row))
        f = rng.randrange(5)
        out += bytes([f]) + bytes(
            (v - expected(f, row[i - back] if i >= back else 0, above[i], above[i - back] if i >= back else 0)) & 255
            for i, v in enumerate(row))
        above = row
    return out


def make(rng, kind, depth, w, h, interlaced, clear, way, smooth=False):
    """A file and its pixels. `way` is how zlib compresses."""
    n, top = SAMPLES[kind], (1 << depth) - 1
    palette = [tuple(rng.randrange(256) for _ in range(3)) for _ in range(min(1 << depth, 200))]
    most = len(palette) - 1 if kind == 3 else top
    if smooth:
        pixels = [[[(x * 3 + y * (s + 1) + rng.randrange(3)) % (most + 1) for s in range(n)] for x in range(w)] for y in range(h)]
    else:
        pixels = [[[rng.randrange(most + 1) for _ in range(n)] for _ in range(w)] for _ in range(h)]
    alphas = [rng.randrange(256) for _ in range(rng.randrange(1, len(palette) + 1))]
    key = pixels[h // 2][w // 2]

    def color(s):
        byte = lambda v: (v * 255 + top // 2) // top
        if kind == 3:
            return (alphas[s[0]] if clear and s[0] < len(alphas) else 255, *palette[s[0]])
        if kind in (4, 6):
            alpha = byte(s[-1])
        else:
            alpha = 0 if clear and s == key else 255
        return (alpha, *map(byte, s[:3] if n > 2 else [s[0]] * 3))

    raw = b""
    for x0, y0, dx, dy in PASSES if interlaced else [(0, 0, 1, 1)]:
        rows = [pack([s for p in row[x0::dx] for s in p], depth) for row in pixels[y0::dy]]
        if rows and rows[0]:
            raw += filtered(rows, max(1, n * depth // 8), rng)
    level, strategy = way
    z = zlib.compressobj(level, zlib.DEFLATED, 15, 9, strategy)
    packed = z.compress(raw) + z.flush()

    file = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, depth, kind, 0, 0, interlaced))
    file += chunk(b"gAMA", struct.pack(">I", 45455)) + chunk(b"teSt", b"nobody knows this")
    if kind == 3:
        file += chunk(b"PLTE", b"".join(map(bytes, palette)))
    if clear:
        file += chunk(b"tRNS", bytes(alphas) if kind == 3 else b"".join(struct.pack(">H", s) for s in key))
    # In several pieces, one of them empty
    cut = len(packed) // 3
    for part in (packed[:cut], b"", packed[cut:]):
        file += chunk(b"IDAT", part)
    file += chunk(b"tEXt", b"Title\0x") + chunk(b"IEND", b"")
    return file, b"".join(bytes(color(p)) for row in pixels for p in row)


def write(path):
    rng = random.Random(12)
    ways = [(0, 0), (9, zlib.Z_FIXED), (9, 0), (1, zlib.Z_HUFFMAN_ONLY), (6, zlib.Z_RLE)]
    every = []
    for kind, depths in DEPTHS.items():
        for depth in depths:
            for interlaced in (0, 1):
                for clear in (False, True) if kind < 4 else (False,):
                    sizes = [(1, 1), (3, 2), (5, 9), (17, 13), (33, 8)]
                    for i, (w, h) in enumerate(sizes):
                        every.append((kind, depth, w, h, interlaced, clear, ways[(i + len(every)) % 5]))
    # Large enough for long codes, far distances and several blocks
    for kind, depth, interlaced in ((2, 8, 0), (6, 8, 1), (0, 16, 0), (3, 8, 1)):
        every.append((kind, depth, 260, 180, interlaced, False, (9, 0), True))
    with open(path, "wb") as out:
        for args in every:
            file, pixels = make(rng, *args)
            name = "kind {} depth {} {}x{} interlaced {} clear {} way {}".format(*args).encode()
            for part in (name, struct.pack(">II", *args[2:4]), file, pixels):
                out.write(struct.pack(">I", len(part)) + part)


def read(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    at, packed, names = 8, b"", []
    while at < len(data):
        length = struct.unpack(">I", data[at:at + 4])[0]
        name, body = data[at + 4:at + 8], data[at + 8:at + 8 + length]
        assert chunk(name, body) == data[at:at + 12 + length], name
        names.append(name)
        if name == b"IHDR":
            w, h, depth, kind, *rest = struct.unpack(">IIBBBBB", body)
            assert depth == 8 and kind in (2, 6) and rest == [0, 0, 0]
        if name == b"IDAT":
            packed += body
        at += 12 + length
    assert names == [b"IHDR", b"IDAT", b"IEND"]
    raw, n = zlib.decompress(packed), SAMPLES[kind]
    assert len(raw) == h * (w * n + 1)
    out, above = bytearray(struct.pack(">II", w, h)), bytes(w * n)
    for y in range(h):
        f, *row = raw[y * (w * n + 1):(y + 1) * (w * n + 1)]
        for i in range(w * n):
            left, corner = (row[i - n], above[i - n]) if i >= n else (0, 0)
            row[i] = (row[i] + expected(f, left, above[i], corner)) & 255
        for i in range(0, w * n, n):
            out += bytes([row[i + 3] if n == 4 else 255, *row[i:i + 3]])
        above = row
    sys.stdout.buffer.write(out)


{"write": write, "read": read}[sys.argv[1]](sys.argv[2])
