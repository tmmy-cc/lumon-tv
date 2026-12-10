"""Lists the connectors with their modes, the CRTCs and the planes with their formats, through libdrm.

Run on the box while no process owns the display: python3 drm-probe.py
"""
import ctypes
import os

drm = ctypes.CDLL("libdrm.so.2", use_errno=True)
fd = os.open("/dev/dri/card0", os.O_RDWR)
drm.drmSetClientCap(fd, 2, 1)
drm.drmSetClientCap(fd, 3, 1)


class Res(ctypes.Structure):
    _fields_ = [("count_fbs", ctypes.c_int), ("fbs", ctypes.POINTER(ctypes.c_uint32)),
                ("count_crtcs", ctypes.c_int), ("crtcs", ctypes.POINTER(ctypes.c_uint32)),
                ("count_connectors", ctypes.c_int), ("connectors", ctypes.POINTER(ctypes.c_uint32)),
                ("count_encoders", ctypes.c_int), ("encoders", ctypes.POINTER(ctypes.c_uint32)),
                ("min_width", ctypes.c_uint32), ("max_width", ctypes.c_uint32), ("min_height", ctypes.c_uint32), ("max_height", ctypes.c_uint32)]


class Mode(ctypes.Structure):
    _fields_ = [("clock", ctypes.c_uint32), ("hdisplay", ctypes.c_uint16), ("hsync_start", ctypes.c_uint16), ("hsync_end", ctypes.c_uint16),
                ("htotal", ctypes.c_uint16), ("hskew", ctypes.c_uint16), ("vdisplay", ctypes.c_uint16), ("vsync_start", ctypes.c_uint16),
                ("vsync_end", ctypes.c_uint16), ("vtotal", ctypes.c_uint16), ("vscan", ctypes.c_uint16), ("vrefresh", ctypes.c_uint32),
                ("flags", ctypes.c_uint32), ("type", ctypes.c_uint32), ("name", ctypes.c_char * 32)]


class Conn(ctypes.Structure):
    _fields_ = [("connector_id", ctypes.c_uint32), ("encoder_id", ctypes.c_uint32), ("connector_type", ctypes.c_uint32),
                ("connector_type_id", ctypes.c_uint32), ("connection", ctypes.c_int), ("mmWidth", ctypes.c_uint32), ("mmHeight", ctypes.c_uint32),
                ("subpixel", ctypes.c_int), ("count_modes", ctypes.c_int), ("modes", ctypes.POINTER(Mode)),
                ("count_props", ctypes.c_int), ("props", ctypes.POINTER(ctypes.c_uint32)), ("prop_values", ctypes.POINTER(ctypes.c_uint64)),
                ("count_encoders", ctypes.c_int), ("encoders", ctypes.POINTER(ctypes.c_uint32))]


class PlaneRes(ctypes.Structure):
    _fields_ = [("count_planes", ctypes.c_uint32), ("planes", ctypes.POINTER(ctypes.c_uint32))]


class Plane(ctypes.Structure):
    _fields_ = [("count_formats", ctypes.c_uint32), ("formats", ctypes.POINTER(ctypes.c_uint32)), ("plane_id", ctypes.c_uint32),
                ("crtc_id", ctypes.c_uint32), ("fb_id", ctypes.c_uint32), ("crtc_x", ctypes.c_uint32), ("crtc_y", ctypes.c_uint32),
                ("x", ctypes.c_uint32), ("y", ctypes.c_uint32), ("possible_crtcs", ctypes.c_uint32), ("gamma_size", ctypes.c_uint32)]


class ObjProps(ctypes.Structure):
    _fields_ = [("count_props", ctypes.c_uint32), ("props", ctypes.POINTER(ctypes.c_uint32)), ("prop_values", ctypes.POINTER(ctypes.c_uint64))]


class Prop(ctypes.Structure):
    _fields_ = [("prop_id", ctypes.c_uint32), ("flags", ctypes.c_uint32), ("name", ctypes.c_char * 32)]


drm.drmModeGetResources.restype = ctypes.POINTER(Res)
drm.drmModeGetConnector.restype = ctypes.POINTER(Conn)
drm.drmModeGetPlaneResources.restype = ctypes.POINTER(PlaneRes)
drm.drmModeGetPlane.restype = ctypes.POINTER(Plane)
drm.drmModeObjectGetProperties.restype = ctypes.POINTER(ObjProps)
drm.drmModeGetProperty.restype = ctypes.POINTER(Prop)

res = drm.drmModeGetResources(fd).contents
print("crtcs", [res.crtcs[i] for i in range(res.count_crtcs)], "max", res.max_width, res.max_height)
for i in range(res.count_connectors):
    c = drm.drmModeGetConnector(fd, res.connectors[i]).contents
    print("connector", c.connector_id, "type", c.connector_type, "connection", c.connection, "encoder", c.encoder_id)
    for j in range(c.count_modes):
        m = c.modes[j]
        print("   mode %-12s %dx%d @%d clock=%d type=%#x flags=%#x" % (m.name.decode(), m.hdisplay, m.vdisplay, m.vrefresh, m.clock, m.type, m.flags))
planes = drm.drmModeGetPlaneResources(fd).contents
for i in range(planes.count_planes):
    p = drm.drmModeGetPlane(fd, planes.planes[i]).contents
    fmts = ",".join(bytes((f >> s) & 0xFF for s in (0, 8, 16, 24)).decode() for f in p.formats[:p.count_formats])
    props = drm.drmModeObjectGetProperties(fd, p.plane_id, 0xEEEEEEEE).contents
    kinds = {}
    for k in range(props.count_props):
        name = drm.drmModeGetProperty(fd, props.props[k]).contents.name.decode()
        kinds[name] = props.prop_values[k]
    print("plane", p.plane_id, "crtcs", hex(p.possible_crtcs), "crtc", p.crtc_id, "fb", p.fb_id, "type", kinds.get("type"), "formats", fmts)
