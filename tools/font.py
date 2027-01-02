#!/usr/bin/env python3
"""Makes font/src/*.bin, the outlines of the smooth fonts, from font files.

    python3 tools/font.py Inter-Regular.otf Inter-SemiBold.otf JetBrainsMono-Regular.ttf

Needs nothing but Python. Lengths are in 1024ths of the font's size, upwards.
Numbers are little-endian. A file has

    u16 x-height, height of capitals, number of left and of right classes
    u16 advance width of each character, in the order of `characters`
    u16 where each outline begins, and where the last one ends
    u8  class of each character for kerning, as the left one; then as the right one
    i8  kerning: a row for each left class
    outlines: a byte with the kind (0 move, 1 line, 2 curve) in its high 2 bits
        and how many follow; then 1, 1 or 3 points of each, as differences to the
        point before, zigzag and 7 bits to a byte
"""
import struct, sys

EXTRA = "ŒœŠšŽžŸ–—‘’‚“”„•…€™←↑→↓−"  # the same as in font/src/lib.rs
characters = [*range(32, 127), *range(160, 256), *map(ord, EXTRA)]


class Font:
    def __init__(self, path):
        self.data = data = open(path, "rb").read()
        self.tables = {}
        for i in range(self.u16(4)):
            tag, _, at, _ = struct.unpack_from(">4sIII", data, 12 + 16 * i)
            self.tables[tag.decode()] = at
        self.em = self.u16(self.tables["head"] + 18)
        self.advances = self.u16(self.tables["hhea"] + 34)
        self.read_cmap()
        self.outline = self.glyf if "glyf" in self.tables else self.cff
        if "CFF " in self.tables:
            self.read_cff()

    def u16(self, at): return struct.unpack_from(">H", self.data, at)[0]
    def i16(self, at): return struct.unpack_from(">h", self.data, at)[0]
    def u32(self, at): return struct.unpack_from(">I", self.data, at)[0]

    def advance(self, glyph):
        return self.u16(self.tables["hmtx"] + 4 * min(glyph, self.advances - 1))

    def read_cmap(self):
        base, self.cmap = self.tables["cmap"], {}
        for i in range(self.u16(base + 2)):
            at = base + self.u32(base + 4 + 8 * i + 4)
            if self.u16(at) == 4:
                n = self.u16(at + 6) // 2
                for s in range(n):
                    end, start = self.u16(at + 14 + 2 * s), self.u16(at + 16 + 2 * n + 2 * s)
                    delta, where = self.u16(at + 16 + 4 * n + 2 * s), at + 16 + 6 * n + 2 * s
                    for c in range(start, min(end, 0xFFFE) + 1):
                        offset = self.u16(where)
                        g = self.u16(where + offset + 2 * (c - start)) if offset else c
                        if g:
                            self.cmap[c] = (g + delta) & 0xFFFF

    # --- TrueType outlines: lists of (kind, points) with absolute positions

    def glyf(self, glyph):
        loca, long = self.tables["loca"], self.u16(self.tables["head"] + 50)
        place = (lambda g: self.u32(loca + 4 * g)) if long else (lambda g: 2 * self.u16(loca + 2 * g))
        if place(glyph) == place(glyph + 1):
            return []
        at = self.tables["glyf"] + place(glyph)
        contours, at, out = self.i16(at), at + 10, []
        if contours < 0:
            while True:
                flags, part = self.u16(at), self.u16(at + 2)
                assert flags & 2 and not flags & 0xC8, "parts are only moved"
                dx, dy = (self.i16(at + 4), self.i16(at + 6)) if flags & 1 else struct.unpack_from(">bb", self.data, at + 4)
                out += [(k, [(x + dx, y + dy) for x, y in p]) for k, p in self.glyf(part)]
                at += 8 if flags & 1 else 6
                if not flags & 0x20:
                    return out
        ends = [self.u16(at + 2 * i) for i in range(contours)]
        at += 2 * contours
        at += 2 + self.u16(at)
        flags = []
        while len(flags) <= ends[-1]:
            f = self.data[at]; at += 1
            flags.append(f)
            if f & 8:
                flags += [f] * self.data[at]; at += 1
        axes = []
        for short, same in (2, 16), (4, 32):
            v, all = 0, []
            for f in flags:
                if f & short:
                    v += self.data[at] if f & same else -self.data[at]; at += 1
                elif not f & same:
                    v += self.i16(at); at += 2
                all.append(v)
            axes.append(all)
        first = 0
        for end in ends:
            p = [(x, y, f & 1) for x, y, f in list(zip(*axes, flags))[first:end + 1]]
            first = end + 1
            full = []  # with the points in the middle that are left out
            for a, b in zip(p, p[1:] + p[:1]):
                full.append(a)
                if not a[2] and not b[2]:
                    full.append(((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, 1))
            start = next(i for i, q in enumerate(full) if q[2])
            full = full[start:] + full[:start + 1]
            out.append((0, [full[0][:2]]))
            i = 1
            while i < len(full):
                a, b = full[i - 1], full[i]
                if b[2]:
                    out.append((1, [b[:2]])); i += 1
                    continue
                c = full[i + 1]; i += 2
                third = lambda q: tuple(e + (m - e) * 2 / 3 for e, m in zip(q[:2], b))
                out.append((2, [third(a), third(c), c[:2]]))
        return out

    # --- CFF outlines

    def index(self, at):
        n = self.u16(at)
        if n == 0:
            return [], at + 2
        size = self.data[at + 2]
        offsets = [int.from_bytes(self.data[at + 3 + i * size:][:size], "big") for i in range(n + 1)]
        base = at + 2 + (n + 1) * size
        return [self.data[base + a:base + b] for a, b in zip(offsets, offsets[1:])], base + offsets[-1]

    def dictionary(self, data):
        out, stack, i = {}, [], 0
        while i < len(data):
            b = data[i]; i += 1
            if b <= 21:
                if b == 12:
                    b = 1200 + data[i]; i += 1
                out[b], stack = stack, []
            elif b == 28:
                stack.append(struct.unpack_from(">h", data, i)[0]); i += 2
            elif b == 29:
                stack.append(struct.unpack_from(">i", data, i)[0]); i += 4
            elif b == 30:
                while data[i] & 15 != 15:
                    i += 1
                i += 1
                stack.append(None)  # a fraction: nothing that is needed here
            elif b < 247:
                stack.append(b - 139)
            else:
                stack.append((b - 247) * 256 + data[i] + 108 if b < 251 else -(b - 251) * 256 - data[i] - 108); i += 1
        return out

    def read_cff(self):
        base = self.tables["CFF "]
        _, at = self.index(base + self.data[base + 2])
        tops, at = self.index(at)
        _, at = self.index(at)
        self.shared, _ = self.index(at)
        top = self.dictionary(tops[0])
        self.programs, _ = self.index(base + top[17][0])
        assert 1230 not in top, "not for fonts with several private parts"
        size, where = top[18]
        private = self.dictionary(self.data[base + where:][:size])
        self.own, _ = self.index(base + where + private[19][0]) if 19 in private else ([], 0)

    def cff(self, glyph):
        out, stack, pos, hints = [], [], [0, 0], 0

        def go(dx, dy):
            pos[0] += dx; pos[1] += dy
            return tuple(pos)

        def curve(*d):
            out.append((2, [go(*d[0:2]), go(*d[2:4]), go(*d[4:6])]))

        def run(code):
            nonlocal hints, stack
            i = 0
            while i < len(code):
                b = code[i]; i += 1
                if b >= 32 or b == 28:
                    if b == 28:
                        stack.append(struct.unpack_from(">h", code, i)[0]); i += 2
                    elif b < 247:
                        stack.append(b - 139)
                    elif b < 255:
                        stack.append((b - 247) * 256 + code[i] + 108 if b < 251 else -(b - 251) * 256 - code[i] - 108); i += 1
                    else:
                        stack.append(struct.unpack_from(">i", code, i)[0] / 65536); i += 4
                    continue
                if b in (10, 29):
                    all = self.own if b == 10 else self.shared
                    n = stack.pop() + (107 if len(all) < 1240 else 1131 if len(all) < 33900 else 32768)
                    if run(all[n]):
                        return True
                    continue
                if b == 11:
                    return False
                s = stack
                stack = []
                if b == 14:
                    return True
                if b in (1, 3, 18, 23):
                    hints += len(s) // 2
                elif b in (19, 20):
                    hints += len(s) // 2
                    i += (hints + 7) // 8
                elif b in (21, 22, 4):  # the width may come first
                    out.append((0, [go(*s[-2:])] if b == 21 else [go(s[-1], 0)] if b == 22 else [go(0, s[-1])]))
                elif b == 5:
                    out.extend((1, [go(*s[k:k + 2])]) for k in range(0, len(s), 2))
                elif b in (6, 7):
                    out.extend((1, [go(v, 0) if (b == 6) == (k % 2 == 0) else go(0, v)]) for k, v in enumerate(s))
                elif b in (8, 24):
                    for k in range(0, len(s) - 5, 6):
                        curve(*s[k:k + 6])
                    if b == 24:
                        out.append((1, [go(*s[-2:])]))
                elif b == 25:
                    out.extend((1, [go(*s[k:k + 2])]) for k in range(0, len(s) - 6, 2))
                    curve(*s[-6:])
                elif b in (26, 27):
                    extra = s.pop(0) if len(s) % 4 else 0
                    for k in range(0, len(s), 4):
                        p, q, r, t = s[k:k + 4]
                        curve(*((extra, p, q, r, 0, t) if b == 26 else (p, extra, q, r, t, 0)))
                        extra = 0
                elif b in (30, 31):
                    flat = b == 31
                    for k in range(0, len(s) - 3, 4):
                        p, q, r, t = s[k:k + 4]
                        last = s[k + 4] if len(s) - k == 5 else 0
                        curve(*((p, 0, q, r, last, t) if flat else (0, p, q, r, t, last)))
                        flat = not flat
                elif b == 12:
                    kind = code[i]; i += 1
                    if kind == 35:
                        curve(*s[:6]); curve(*s[6:12])
                    elif kind == 34:
                        curve(s[0], 0, s[1], s[2], s[3], 0); curve(s[4], 0, s[5], -s[2], s[6], 0)
                    elif kind == 36:
                        curve(s[0], s[1], s[2], s[3], s[4], 0); curve(s[5], 0, s[6], s[7], s[8], -s[1] - s[3] - s[7])
                    elif kind == 37:
                        dx, dy = s[0] + s[2] + s[4] + s[6] + s[8], s[1] + s[3] + s[5] + s[7] + s[9]
                        curve(*s[:6])
                        curve(*s[6:10], *((s[10], -dy) if abs(dx) > abs(dy) else (-dx, s[10])))
                    else:
                        raise ValueError(f"operator 12 {kind}")
                else:
                    raise ValueError(f"operator {b}")
        run(self.programs[glyph])
        return out

    # --- Kerning, from the pair adjustments in GPOS

    def coverage(self, at):
        kind, n = self.u16(at), self.u16(at + 2)
        if kind == 1:
            return {self.u16(at + 4 + 2 * i): i for i in range(n)}
        out = {}
        for i in range(n):
            a, b, first = (self.u16(at + 4 + 6 * i + 2 * k) for k in range(3))
            out.update((g, first + g - a) for g in range(a, b + 1))
        return out

    def classes(self, at):
        if self.u16(at) == 1:
            first = self.u16(at + 2)
            return {first + i: self.u16(at + 6 + 2 * i) for i in range(self.u16(at + 4))}
        out = {}
        for i in range(self.u16(at + 2)):
            a, b, c = (self.u16(at + 4 + 6 * i + 2 * k) for k in range(3))
            out.update((g, c) for g in range(a, b + 1))
        return out

    def kerning(self, glyphs):
        out, base = {}, self.tables["GPOS"]
        features, lookups = base + self.u16(base + 6), base + self.u16(base + 8)
        chosen = set()
        for i in range(self.u16(features)):
            if self.data[features + 2 + 6 * i:][:4] == b"kern":
                f = features + self.u16(features + 2 + 6 * i + 4)
                chosen |= {self.u16(f + 4 + 2 * k) for k in range(self.u16(f + 2))}
        for l in sorted(chosen):
            lookup, done = lookups + self.u16(lookups + 2 + 2 * l), set()
            for k in range(self.u16(lookup + 4)):
                at, kind = lookup + self.u16(lookup + 6 + 2 * k), self.u16(lookup)
                if kind == 9:
                    kind, at = self.u16(at + 2), at + self.u32(at + 4)
                assert kind == 2, "only pairs"
                covered, one, two = self.coverage(at + self.u16(at + 2)), self.u16(at + 4), self.u16(at + 6)
                assert one == 4 and two == 0, "only the left one's advance"
                if self.u16(at) == 1:
                    for g in glyphs & covered.keys():
                        pairs = at + self.u16(at + 10 + 2 * covered[g])
                        for p in range(self.u16(pairs)):
                            pair = g, self.u16(pairs + 2 + 4 * p)
                            if pair not in done and pair[1] in glyphs:
                                out[pair] = out.get(pair, 0) + self.i16(pairs + 4 + 4 * p)
                                done.add(pair)
                else:
                    left, right, n = self.classes(at + self.u16(at + 8)), self.classes(at + self.u16(at + 10)), self.u16(at + 14)
                    for g in glyphs & covered.keys():
                        for h in glyphs:
                            if (g, h) not in done:
                                out[g, h] = out.get((g, h), 0) + self.i16(at + 16 + 2 * (left.get(g, 0) * n + right.get(h, 0)))
                                done.add((g, h))
        return out


def encode(outline, scale):
    out, pos, run = bytearray(), [0, 0], None
    for kind, points in outline:
        if run is None or out[run] >> 6 != kind or out[run] & 63 == 63:
            run = len(out)
            out.append(kind << 6)
        out[run] += 1
        for point in points:
            for axis in 0, 1:
                v = round(point[axis] * scale)
                d, pos[axis] = v - pos[axis], v
                d = d << 1 if d >= 0 else -d << 1 | 1
                while d > 127:
                    out.append(d & 127 | 128)
                    d >>= 7
                out.append(d)
    return bytes(out)


def make(path, name, scale=1):
    font = Font(path)
    scale *= 1024 / font.em
    glyphs = [font.cmap[c] for c in characters]
    outlines = [encode(font.outline(g), scale) for g in glyphs]
    kerning = font.kerning(set(glyphs)) if name != "mono" else {}
    clamp = lambda v: max(-128, min(127, round(v * scale)))
    table = [[clamp(kerning.get((a, b), 0)) for b in glyphs] for a in glyphs]
    rows = sorted(set(map(tuple, table)))
    left = [rows.index(tuple(r)) for r in table]
    columns = sorted(set(zip(*rows)))
    right = [columns.index(c) for c in zip(*rows)]
    top = lambda c: round(max(y for _, p in font.outline(font.cmap[ord(c)]) for _, y in p) * scale)
    out = struct.pack("<4H", top("x"), top("H"), len(rows), len(columns))
    out += struct.pack(f"<{len(glyphs)}H", *(round(font.advance(g) * scale) for g in glyphs))
    places = [0]
    for o in outlines:
        places.append(places[-1] + len(o))
    out += struct.pack(f"<{len(places)}H", *places) + bytes(left) + bytes(right)
    out += b"".join(struct.pack(f"{len(columns)}b", *(c[r] for c in columns)) for r in range(len(rows)))
    out += b"".join(outlines)
    with open(f"font/src/{name}.bin", "wb") as f:
        f.write(out)
    print(name, len(out), "bytes, outlines", places[-1], "kerning", len(rows), "x", len(columns))


if __name__ == "__main__":
    make(sys.argv[1], "regular")
    make(sys.argv[2], "semibold")
    make(sys.argv[3], "mono", 8 / 13 / 0.6)  # 8 pixels wide at size 13; its advance is 0.6
