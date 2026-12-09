"""Sets properties of the first DRM CRTC through libdrm: drm-set.py name=value ...

A numeric value is set as it is; any other value is passed as a blob (the Dolby Vision engine reads
commands such as "enable_fel 1" from the blob property dv_debug). The properties can only be set
while no other process owns the display, so the supervisor runs this between stopping the browser and
starting it again. Prints one line per property.

`--wait name=value ... [--timeout seconds]` instead waits until the properties have those values (read-only
status properties such as dv_status and dv_video_on are readable while another process owns the display)
and exits 1 on timeout.
"""
import ctypes
import os
import sys

DRM_MODE_OBJECT_CRTC = 0xCCCCCCCC

drm = ctypes.CDLL("libdrm.so.2", use_errno=True)


class Resources(ctypes.Structure):
    _fields_ = [("count_fbs", ctypes.c_int), ("fbs", ctypes.POINTER(ctypes.c_uint32)),
                ("count_crtcs", ctypes.c_int), ("crtcs", ctypes.POINTER(ctypes.c_uint32))]


class ObjProps(ctypes.Structure):
    _fields_ = [("count_props", ctypes.c_uint32), ("props", ctypes.POINTER(ctypes.c_uint32)),
                ("prop_values", ctypes.POINTER(ctypes.c_uint64))]


class Prop(ctypes.Structure):
    _fields_ = [("prop_id", ctypes.c_uint32), ("flags", ctypes.c_uint32), ("name", ctypes.c_char * 32)]


drm.drmModeGetResources.restype = ctypes.POINTER(Resources)
drm.drmModeObjectGetProperties.restype = ctypes.POINTER(ObjProps)
drm.drmModeGetProperty.restype = ctypes.POINTER(Prop)

fd = os.open("/dev/dri/card0", os.O_RDWR)
crtc = drm.drmModeGetResources(fd).contents.crtcs[0]
props = drm.drmModeObjectGetProperties(fd, crtc, DRM_MODE_OBJECT_CRTC).contents
ids = {}
for i in range(props.count_props):
    prop = drm.drmModeGetProperty(fd, props.props[i]).contents
    ids[prop.name.decode()] = prop.prop_id

def value_of(prop_id):
    current = drm.drmModeObjectGetProperties(fd, crtc, DRM_MODE_OBJECT_CRTC).contents
    for i in range(current.count_props):
        if current.props[i] == prop_id:
            return current.prop_values[i]
    return None


if sys.argv[1:2] == ["--wait"]:
    import time
    args = sys.argv[2:]
    timeout = 5.0
    if "--timeout" in args:
        i = args.index("--timeout")
        timeout = float(args[i + 1])
        del args[i:i + 2]
    wanted = {a.partition("=")[0]: int(a.partition("=")[2]) for a in args}
    deadline = time.time() + timeout
    while True:
        seen = {name: value_of(ids[name]) for name in wanted}
        if seen == wanted:
            print("reached", seen)
            sys.exit(0)
        if time.time() > deadline:
            print("timeout, still", seen)
            sys.exit(1)
        time.sleep(0.05)

status = 0
for arg in sys.argv[1:]:
    name, _, value = arg.partition("=")
    if name not in ids:
        print("%s: no such property" % name)
        status = 1
        continue
    if value.lstrip("-").isdigit():
        number = int(value)
    else:
        data = value.encode()
        blob = ctypes.c_uint32()
        if drm.drmModeCreatePropertyBlob(fd, data, len(data), ctypes.byref(blob)):
            print("%s: blob failed: %s" % (name, os.strerror(ctypes.get_errno())))
            status = 1
            continue
        number = blob.value
    result = drm.drmModeObjectSetProperty(fd, crtc, DRM_MODE_OBJECT_CRTC, ids[name], number)
    print("%s=%s: %s" % (name, value, "ok" if result == 0 else os.strerror(ctypes.get_errno())))
    status |= result != 0
sys.exit(status)
