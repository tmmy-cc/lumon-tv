"""Keeps the top <height> rows of a PNG, in place. Standard library only.

PNG scanlines are filtered against the rows above them, never the rows below, so the first rows of
the pixel data stay valid when the rest is dropped. Handles non-interlaced images.

Usage: crop-top.py <file.png> <height>
"""
import struct
import sys
import zlib


def chunks(data):
    pos = 8
    while pos < len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        yield kind, data[pos + 8:pos + 8 + length]
        pos += 12 + length


def chunk(kind, payload):
    body = kind + payload
    return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


path, height = sys.argv[1], int(sys.argv[2])
data = open(path, "rb").read()
assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"

ihdr = None
idat = b""
for kind, payload in chunks(data):
    if kind == b"IHDR":
        ihdr = payload
    elif kind == b"IDAT":
        idat += payload

width, old_height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", ihdr)
assert interlace == 0, "interlaced PNG"
assert height <= old_height
channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}[color]
stride = 1 + (width * channels * depth + 7) // 8
raw = zlib.decompress(idat)[: height * stride]

out = b"\x89PNG\r\n\x1a\n"
out += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, depth, color, 0, 0, 0))
out += chunk(b"IDAT", zlib.compress(raw, 6))
out += chunk(b"IEND", b"")
open(path, "wb").write(out)
