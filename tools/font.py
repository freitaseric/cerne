#!/usr/bin/env python3
"""Makes font/src/mono-*.bin, the smooth font of Seiva, from JetBrains Mono.

    python3 tools/font.py path/to/JetBrainsMono-Regular.ttf

Needs Pillow. Each glyph is W x 2W pixels of coverage, 4 bits each, the left one
in the high half; characters 32 to 255."""
import sys
from PIL import Image, ImageDraw, ImageFont

for width in (8, 16, 32):
    height = 2 * width
    font = ImageFont.truetype(sys.argv[1], width / 0.6)  # its advance is 0.6 em
    data = bytearray()
    for code in range(32, 256):
        cell = Image.new("L", (width, height))
        char = " " if 127 <= code < 160 else chr(code)
        ImageDraw.Draw(cell).text((0, height * 25 // 32), char, fill=255, font=font, anchor="ls")
        p = [(v + 8) // 17 for v in cell.tobytes()]
        data += bytes(a << 4 | b for a, b in zip(p[::2], p[1::2]))
    with open(f"font/src/mono-{width}x{height}.bin", "wb") as f:
        f.write(data)
