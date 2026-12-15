#!/usr/bin/env python3
"""The extension's icon: a speaker sending sound, in the player's look — a white
speaker on DOS blue, three waves in the analyzer's green, yellow and red.

Drawn as pixel art on a 32 × 32 grid; each icon size is the grid's area mean under
the icon's pixels (8 × 8 samples each), with round transparent corners. Writes
icons/{16,32,48,128}.png; --check only compares their pixels (zlib's bytes may differ
between versions) and fails if a file is missing or stale. No libraries: plain zlib.
"""

import math
import pathlib
import struct
import sys
import zlib

GRID = 32
SIZES = (16, 32, 48, 128)
BLUE = (0x00, 0x00, 0xA8)
CORNER = 22 / 128  # of the side


def hexc(s):
    return tuple(int(s[i : i + 2], 16) for i in (1, 3, 5))


def grid():
    """The 32 × 32 picture: a dict (x, y) → (r, g, b), the rest is blue."""
    px = {}

    def put(x, y, c):
        if 0 <= x < GRID and 0 <= y < GRID:
            px[(x, y)] = c

    def inside_poly(pts, x, y):
        inside = False
        for i in range(len(pts)):
            (ax, ay), (bx, by) = pts[i], pts[i - 1]
            if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / (by - ay) + ax:
                inside = not inside
        return inside

    # the speaker from the side: the magnet (grey) and the cone (white)
    x0 = 3
    for y in range(13, 19):
        for x in range(x0, x0 + 4):
            put(x, y, hexc("#a8a8a8"))
    cone = [(x0 + 4, 13), (x0 + 10, 7), (x0 + 10, 25), (x0 + 4, 19)]
    for y in range(GRID):
        for x in range(GRID):
            if inside_poly(cone, x + 0.5, y + 0.5):
                put(x, y, hexc("#ffffff"))
    # the waves, within ±48° of straight ahead
    for r0, c in ((5, "#54fc54"), (9, "#fcfc54"), (13, "#fc5454")):
        for y in range(GRID):
            for x in range(GRID):
                dx, dy = x + 0.5 - 11, y + 0.5 - 16
                r, a = math.hypot(dx, dy), math.degrees(math.atan2(dy, dx))
                if r0 <= r < r0 + 2.4 and -48 <= a <= 48:
                    put(x, y, hexc(c))
    return px


def render(size, px):
    """RGBA bytes of one size."""
    n, out = 8, bytearray()
    corner = CORNER * size
    for py in range(size):
        for qx in range(size):
            acc, hits = [0, 0, 0], 0
            for sy in range(n):
                for sx in range(n):
                    x, y = qx + (sx + 0.5) / n, py + (sy + 0.5) / n
                    cx = min(max(x, corner), size - corner)
                    cy = min(max(y, corner), size - corner)
                    if math.hypot(x - cx, y - cy) > corner:
                        continue
                    c = px.get((int(x * GRID / size), int(y * GRID / size)), BLUE)
                    for i in range(3):
                        acc[i] += c[i]
                    hits += 1
            if hits:
                out += bytes(round(v / hits) for v in acc) + bytes([round(255 * hits / n / n)])
            else:
                out += b"\0\0\0\0"
    return bytes(out)


def png(size, rgba):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    rows = b"".join(b"\0" + rgba[y * size * 4 : (y + 1) * size * 4] for y in range(size))
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def pixels(data):
    """The RGBA bytes of a PNG this script wrote (filter 0 on every row), or None."""
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        return None
    at, idat, size = 8, b"", 0
    while at < len(data):
        (n,) = struct.unpack(">I", data[at : at + 4])
        kind, body = data[at + 4 : at + 8], data[at + 8 : at + 8 + n]
        if kind == b"IHDR":
            size = struct.unpack(">I", body[:4])[0]
        elif kind == b"IDAT":
            idat += body
        at += 12 + n
    raw = zlib.decompress(idat)
    stride = size * 4 + 1
    if any(raw[y * stride] for y in range(size)):
        return None
    return b"".join(raw[y * stride + 1 : (y + 1) * stride] for y in range(size))


def main():
    check = sys.argv[1:] == ["--check"]
    here = pathlib.Path(__file__).resolve().parent / "icons"
    px, stale = grid(), []
    for size in SIZES:
        rgba, path = render(size, px), here / f"{size}.png"
        if check:
            if not path.exists() or pixels(path.read_bytes()) != rgba:
                stale.append(path.name)
        else:
            here.mkdir(exist_ok=True)
            path.write_bytes(png(size, rgba))
    if stale:
        sys.exit("иконки устарели, запустите sink/extension/icon.py: " + ", ".join(stale))


if __name__ == "__main__":
    main()
