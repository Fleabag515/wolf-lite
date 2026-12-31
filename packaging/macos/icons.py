#!/usr/bin/env python3
"""The pictures for WolfLite.icns, out of the Windows icon, which has the brand's own drawing
for each size (docs/BRAND.md):  icons.py <wolflite.ico> <folder.iconset>"""
import struct, sys, zlib

ico, out = open(sys.argv[1], "rb").read(), sys.argv[2]
NAMES = {16: ["16x16"], 32: ["32x32", "16x16@2x"], 64: ["32x32@2x"], 128: ["128x128"], 256: ["256x256", "128x128@2x"]}


def png(size, bitmap):
    """From a bitmap: a header of 40 bytes, then rows from the bottom up, blue first."""
    rows = [bitmap[40 + y * size * 4:][:size * 4] for y in reversed(range(size))]
    rgba = b"".join(b"\0" + b"".join(bytes((r[x + 2], r[x + 1], r[x], r[x + 3])) for x in range(0, size * 4, 4)) for r in rows)
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + part(b"IDAT", zlib.compress(rgba, 9)) + part(b"IEND", b"")


for i in range(struct.unpack_from("<H", ico, 4)[0]):
    width, length, at = struct.unpack_from("<B7xII", ico, 6 + 16 * i)
    size, image = width or 256, ico[at:at + length]
    for name in NAMES.pop(size, []):
        open(f"{out}/icon_{name}.png", "wb").write(image if image[:4] == b"\x89PNG" else png(size, image))
assert not NAMES, f"sizes missing: {list(NAMES)}"
