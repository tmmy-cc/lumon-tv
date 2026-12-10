"""Prints the properties of the first CRTC (name and value), read only, through libdrm: python3 drm-crtc.py
The colour and Dolby Vision settings of the display engine are among them; run it before and after a playback and diff."""
import ctypes
import os

drm = ctypes.CDLL("libdrm.so.2", use_errno=True)
fd = os.open("/dev/dri/card0", os.O_RDWR)


class Res(ctypes.Structure):
    _fields_ = [("count_fbs", ctypes.c_int), ("fbs", ctypes.POINTER(ctypes.c_uint32)), ("count_crtcs", ctypes.c_int), ("crtcs", ctypes.POINTER(ctypes.c_uint32))]


class ObjProps(ctypes.Structure):
    _fields_ = [("count_props", ctypes.c_uint32), ("props", ctypes.POINTER(ctypes.c_uint32)), ("prop_values", ctypes.POINTER(ctypes.c_uint64))]


class Prop(ctypes.Structure):
    _fields_ = [("prop_id", ctypes.c_uint32), ("flags", ctypes.c_uint32), ("name", ctypes.c_char * 32)]


drm.drmModeGetResources.restype = ctypes.POINTER(Res)
drm.drmModeObjectGetProperties.restype = ctypes.POINTER(ObjProps)
drm.drmModeGetProperty.restype = ctypes.POINTER(Prop)
crtc = drm.drmModeGetResources(fd).contents.crtcs[0]
props = drm.drmModeObjectGetProperties(fd, crtc, 0xCCCCCCCC).contents
for k in range(props.count_props):
    p = drm.drmModeGetProperty(fd, props.props[k]).contents
    print("%-28s %d" % (p.name.decode(), props.prop_values[k]))
