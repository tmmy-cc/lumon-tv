"""Writes the framebuffer of every active DRM plane to <prefix>-<plane>.raw (the buffer as scanned out),
and prints width, height, format, pitch and modifier. Run on the box as root while the browser runs:
    python3 fb-dump.py /tmp/fb
tools/wpe/fb2png.py converts the dumps on the host.
"""
import ctypes
import mmap
import os
import sys

drm = ctypes.CDLL("libdrm.so.2", use_errno=True)
fd = os.open("/dev/dri/card0", os.O_RDWR)
# whoever opens the device first becomes its master, and a browser that starts later could not set the mode
drm.drmDropMaster(fd)
drm.drmSetClientCap(fd, 2, 1)


class PlaneRes(ctypes.Structure):
    _fields_ = [("count_planes", ctypes.c_uint32), ("planes", ctypes.POINTER(ctypes.c_uint32))]


class Plane(ctypes.Structure):
    _fields_ = [("count_formats", ctypes.c_uint32), ("formats", ctypes.POINTER(ctypes.c_uint32)),
                ("plane_id", ctypes.c_uint32), ("crtc_id", ctypes.c_uint32), ("fb_id", ctypes.c_uint32),
                ("crtc_x", ctypes.c_uint32), ("crtc_y", ctypes.c_uint32), ("x", ctypes.c_uint32), ("y", ctypes.c_uint32),
                ("possible_crtcs", ctypes.c_uint32), ("gamma_size", ctypes.c_uint32)]


class Fb2(ctypes.Structure):
    _fields_ = [("fb_id", ctypes.c_uint32), ("width", ctypes.c_uint32), ("height", ctypes.c_uint32),
                ("pixel_format", ctypes.c_uint32), ("modifier", ctypes.c_uint64), ("flags", ctypes.c_uint32),
                ("handles", ctypes.c_uint32 * 4), ("pitches", ctypes.c_uint32 * 4), ("offsets", ctypes.c_uint32 * 4)]


drm.drmModeGetPlaneResources.restype = ctypes.POINTER(PlaneRes)
drm.drmModeGetPlane.restype = ctypes.POINTER(Plane)
drm.drmModeGetFB2.restype = ctypes.POINTER(Fb2)

prefix = sys.argv[1] if len(sys.argv) > 1 else "/tmp/fb"
res = drm.drmModeGetPlaneResources(fd).contents
for i in range(res.count_planes):
    plane = drm.drmModeGetPlane(fd, res.planes[i]).contents
    if not plane.fb_id:
        continue
    fb = drm.drmModeGetFB2(fd, plane.fb_id)
    if not fb:
        print("plane", plane.plane_id, "fb", plane.fb_id, "GETFB2 failed", os.strerror(ctypes.get_errno()))
        continue
    fb = fb.contents
    fourcc = fb.pixel_format.to_bytes(4, "little").decode()
    print("plane", plane.plane_id, "fb", fb.fb_id, fb.width, "x", fb.height, fourcc, "pitch", fb.pitches[0], "modifier", hex(fb.modifier))
    prime = ctypes.c_int()
    if drm.drmPrimeHandleToFD(fd, fb.handles[0], 0x80002, ctypes.byref(prime)):  # DRM_CLOEXEC | O_RDWR
        print("  export failed:", os.strerror(ctypes.get_errno()))
        continue
    size = fb.pitches[0] * fb.height
    data = mmap.mmap(prime.value, size, mmap.MAP_SHARED, mmap.PROT_READ)
    with open("%s-%d.raw" % (prefix, plane.plane_id), "wb") as out:
        out.write(data[:])
    print("  wrote", size, "bytes")
