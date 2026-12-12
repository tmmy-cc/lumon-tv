#!/usr/bin/env python3
"""Reads one frame of the video layer through /dev/amvideocap0 (the CoreELEC capture module) as BGR24 and writes a PPM.
Usage: video-cap.py out.ppm [width height [device]]   (sizes are multiples of 32; the decoder must be showing a picture;
the device is /dev/amvideocap_cpu for the module of tools/kernel, which also reads 10-bit HEVC)"""
import fcntl, os, struct, sys, time

def iow(nr, size=4): return (1 << 30) | (size << 16) | (ord("V") << 8) | nr
def ior(nr, size=4): return (2 << 30) | (size << 16) | (ord("V") << 8) | nr
out = sys.argv[1]
w = int(sys.argv[2]) if len(sys.argv) > 2 else 1920
h = int(sys.argv[3]) if len(sys.argv) > 3 else 1080
device = sys.argv[4] if len(sys.argv) > 4 else "/dev/amvideocap0"
fd = os.open(device, os.O_RDWR)
for nr, v, size in ((2, w, 4), (3, h, 4), (6, 2, 4), (5, 300, 8)):
    fcntl.ioctl(fd, iow(nr, size), v if size == 4 else struct.pack("Q", v))
n = w * h * 3
data = b""
for attempt in range(30):
    try:
        data = os.pread(fd, n, 0)
        if len(data) == n: break
    except OSError as e:
        print("pread:", e, file=sys.stderr)
    time.sleep(0.1)
print("bytes", len(data), "of", n, "src", [struct.unpack("i", fcntl.ioctl(fd, ior(nr), b"\0\0\0\0"))[0] for nr in (0x20, 0x21, 0x22, 0x31)])
if len(data) == n:
    rgb = bytearray(n); rgb[0::3] = data[2::3]; rgb[1::3] = data[1::3]; rgb[2::3] = data[0::3]
    open(out, "wb").write(b"P6\n%d %d\n255\n" % (w, h) + bytes(rgb))
