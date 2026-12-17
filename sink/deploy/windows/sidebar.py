"""The NSIS installer's pictures in quasar-sink's look: the welcome and finish pages' side
(164 × 314) — the extension's icon on DOS blue with the player's double frame — and the
inner pages' header (150 × 57), the icon at its right. 24-bit BMP, no libraries: the icon's
own pixels (sink/extension/icon.py), a grid cell a square of pixels.
Usage: python3 sidebar.py <sink/extension> <side.bmp> <header.bmp>"""
import importlib.util
import struct
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the extension's folder

spec = importlib.util.spec_from_file_location("icon", f"{sys.argv[1]}/icon.py")
icon = importlib.util.module_from_spec(spec)
spec.loader.exec_module(icon)
px = icon.grid()
BLUE, FRAME, WHITE = icon.BLUE, (0x55, 0x55, 0xFF), (0xFF, 0xFF, 0xFF)


def bmp(path, w, h, at):
    """at(x, y) → (r, g, b); rows bottom up, each padded to 4 bytes."""
    pad = (4 - w * 3 % 4) % 4
    rows = b"".join(
        b"".join(bytes(at(x, y)[::-1]) for x in range(w)) + b"\0" * pad for y in range(h - 1, -1, -1)
    )
    head = struct.pack("<2sIHHI", b"BM", 54 + len(rows), 0, 0, 54)
    info = struct.pack("<IiiHHIIiiII", 40, w, h, 1, 24, 0, len(rows), 2835, 2835, 0, 0)
    open(path, "wb").write(head + info + rows)


def glyph(x0, y0, cell):
    """The icon's pixel at (x, y), None outside it."""
    def at(x, y):
        gx, gy = (x - x0) // cell, (y - y0) // cell
        if 0 <= gx < icon.GRID and 0 <= gy < icon.GRID:
            return px.get((gx, gy), BLUE)
        return None
    return at


def side(x, y, w=164, h=314, g=glyph((164 - 128) // 2, 40, 4)):
    c = g(x, y)
    if c:
        return c
    # the player's double frame, 6 pixels in
    for d in (6, 10):
        if (x in (d, w - 1 - d) and d <= y <= h - 1 - d) or (y in (d, h - 1 - d) and d <= x <= w - 1 - d):
            return FRAME
    return BLUE


bmp(sys.argv[2], 164, 314, side)
bmp(sys.argv[3], 150, 57, lambda x, y, g=glyph(150 - 40, 12, 1): g(x, y) or WHITE)
