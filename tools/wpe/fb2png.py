"""Converts a framebuffer dump (AB24/AR24, premultiplied alpha) to PNG files, standard library only.

Writes <out>-gray.png (composited over mid gray, as the video would show through) and <out>-alpha.png
(the alpha channel as gray). Usage: fb2png.py <dump.raw> <width> <height> <pitch> <out prefix> [fourcc]

The fourcc is the one fb-dump.py prints. AB24 (DRM ABGR8888, the format of the browser plane) has the bytes in the order
R, G, B, A; AR24 (ARGB8888) has B, G, R, A. The default is AB24.
"""
import struct
import sys
import zlib


def png(path, width, height, rows):
    raw = b"".join(b"\x00" + row for row in rows)
    def chunk(tag, data):
        body = tag + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


dump, width, height, pitch, out = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
fourcc = sys.argv[6] if len(sys.argv) > 6 else "AB24"
data = open(dump, "rb").read()
gray, alpha = [], []
bg = 120
for y in range(height):
    line = data[y * pitch:y * pitch + width * 4]
    g, a = bytearray(), bytearray()
    for x in range(0, len(line), 4):
        if fourcc == "AR24":
            b, gr, r, al = line[x], line[x + 1], line[x + 2], line[x + 3]
        else:
            r, gr, b, al = line[x], line[x + 1], line[x + 2], line[x + 3]
        inv = 255 - al
        g += bytes((min(255, r + inv * bg // 255), min(255, gr + inv * bg // 255), min(255, b + inv * bg // 255)))
        a += bytes((al, al, al))
    gray.append(bytes(g))
    alpha.append(bytes(a))
png(out + "-gray.png", width, height, gray)
png(out + "-alpha.png", width, height, alpha)
print("wrote", out + "-gray.png", out + "-alpha.png")
