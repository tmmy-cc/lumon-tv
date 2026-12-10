"""Counts the defects that tools/wpe/tiles.html shows: samples the displayed buffer every 32 pixels and compares the pictures it
rests on with the five the round has (the most common ones); the corner with the clock is left out. Run on the box as root while the page is shown:
    python3 tile-check.py <seconds> [prefix]
With a prefix every new picture is written to <prefix>-<number>.raw, which fb2png.py converts (1920 1080 7680).
"""
import ctypes
import mmap
import os
import sys
import time

drm = ctypes.CDLL("libdrm.so.2", use_errno=True)
fd = os.open("/dev/dri/card0", os.O_RDWR)
# whoever opens the device first becomes its master, and a browser that starts later could not set the mode
drm.drmDropMaster(fd)
drm.drmSetClientCap(fd, 2, 1)


class PlaneRes(ctypes.Structure):
    _fields_ = [("count_planes", ctypes.c_uint32), ("planes", ctypes.POINTER(ctypes.c_uint32))]


class Plane(ctypes.Structure):
    _fields_ = [("count_formats", ctypes.c_uint32), ("formats", ctypes.POINTER(ctypes.c_uint32)),
                ("plane_id", ctypes.c_uint32), ("crtc_id", ctypes.c_uint32), ("fb_id", ctypes.c_uint32)]


class Fb2(ctypes.Structure):
    _fields_ = [("fb_id", ctypes.c_uint32), ("width", ctypes.c_uint32), ("height", ctypes.c_uint32),
                ("pixel_format", ctypes.c_uint32), ("modifier", ctypes.c_uint64), ("flags", ctypes.c_uint32),
                ("handles", ctypes.c_uint32 * 4), ("pitches", ctypes.c_uint32 * 4), ("offsets", ctypes.c_uint32 * 4)]


class GemClose(ctypes.Structure):
    _fields_ = [("handle", ctypes.c_uint32), ("pad", ctypes.c_uint32)]


drm.drmModeGetPlaneResources.restype = ctypes.POINTER(PlaneRes)
drm.drmModeGetPlane.restype = ctypes.POINTER(Plane)
drm.drmModeGetFB2.restype = ctypes.POINTER(Fb2)
drm.drmIoctl.argtypes = [ctypes.c_int, ctypes.c_ulong, ctypes.c_void_p]


# the sampled positions: every 32 pixels, without the corner with the clock
points = [(x, y) for y in range(8, 1080, 32) for x in range(8, 1920, 32) if not (x > 1600 and y < 140)]


def sample(path=None):
    """The buffer of the first active plane and its sampled pixels, or None when it changed on the way; writes it whole to `path`."""
    res = drm.drmModeGetPlaneResources(fd).contents
    for i in range(res.count_planes):
        plane = drm.drmModeGetPlane(fd, res.planes[i])
        fb_id = plane.contents.fb_id
        drm.drmModeFreePlane(plane)
        if not fb_id:
            continue
        info = drm.drmModeGetFB2(fd, fb_id)
        if not info:
            return None
        fb = info.contents
        prime = ctypes.c_int(-1)
        failed = drm.drmPrimeHandleToFD(fd, fb.handles[0], 0x80002, ctypes.byref(prime))
        drm.drmIoctl(fd, 0x40086409, ctypes.byref(GemClose(fb.handles[0], 0)))
        if failed:
            return None
        data = mmap.mmap(prime.value, fb.pitches[0] * fb.height, mmap.MAP_SHARED, mmap.PROT_READ)
        pixels = [bytes(data[y * fb.pitches[0] + x * 4:y * fb.pitches[0] + x * 4 + 4]) for x, y in points]
        if path:
            with open(path, "wb") as out:
                out.write(data[:])
        data.close()
        os.close(prime.value)
        return fb_id, pixels
    return None


def different(a, b):
    """The number of samples that differ visibly between two pictures."""
    return sum(max(abs(p - q) for p, q in zip(x, y)) > 12 for x, y in zip(a, b))


end = time.time() + float(sys.argv[1])
previous = None
unchanged = 0
groups = []  # pictures at rest that look the same: [picture, count]
while time.time() < end:
    current = sample()
    unchanged = unchanged + 1 if current and current == previous else 0
    previous = current
    # the round rests for 1500 ms at its five places and goes on after 350 ms elsewhere
    # (a black screen is the browser starting)
    if unchanged == 5 and len(set(current[1])) > 20:
        for group in groups:
            if different(group[0], current[1]) <= 2:
                group[1] += 1
                break
        else:
            groups.append([current[1], 1, len(groups)])
            if len(sys.argv) > 2:
                sample("%s-%d.raw" % (sys.argv[2], len(groups) - 1))
    time.sleep(0.07)

groups.sort(key=lambda g: -g[1])
good, bad = groups[:5], groups[5:]
for picture, count, number in bad:
    nearest = min(good, key=lambda g: different(picture, g[0]))
    wrong = [points[i] for i, (p, q) in enumerate(zip(picture, nearest[0])) if different([p], [q])]
    xs, ys = [x for x, _ in wrong], [y for _, y in wrong]
    print("defect, picture %d, seen %d times: %d of %d samples differ from picture %d, x %d to %d, y %d to %d"
          % (number, count, len(wrong), len(points), nearest[2], min(xs), max(xs), min(ys), max(ys)))
print("pictures at rest: %d, the five pictures: %s, with defects: %d" % (sum(g[1] for g in groups), [g[1] for g in good], sum(g[1] for g in bad)))
