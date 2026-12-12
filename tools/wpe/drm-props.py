"""Lists the DRM properties of the planes (name, current value, enum names, range, immutable flag, supported formats), through libdrm.

Run on the box: python3 drm-props.py [plane id ...]
"""
import ctypes
import os
import sys

drm = ctypes.CDLL("libdrm.so.2", use_errno=True)
fd = os.open("/dev/dri/card0", os.O_RDWR)
drm.drmSetClientCap(fd, 2, 1)  # universal planes: also the primary and cursor planes
drm.drmSetClientCap(fd, 3, 1)  # atomic: lists the plane properties


class PlaneRes(ctypes.Structure):
    _fields_ = [("count_planes", ctypes.c_uint32), ("planes", ctypes.POINTER(ctypes.c_uint32))]


class ObjProps(ctypes.Structure):
    _fields_ = [("count_props", ctypes.c_uint32), ("props", ctypes.POINTER(ctypes.c_uint32)),
                ("prop_values", ctypes.POINTER(ctypes.c_uint64))]


class Enum(ctypes.Structure):
    _fields_ = [("value", ctypes.c_uint64), ("name", ctypes.c_char * 32)]


class Prop(ctypes.Structure):
    _fields_ = [("prop_id", ctypes.c_uint32), ("flags", ctypes.c_uint32), ("name", ctypes.c_char * 32),
                ("count_values", ctypes.c_int), ("values", ctypes.POINTER(ctypes.c_uint64)),
                ("count_enums", ctypes.c_int), ("enums", ctypes.POINTER(Enum)),
                ("count_blobs", ctypes.c_int), ("blob_ids", ctypes.POINTER(ctypes.c_uint32)),
                ("blob_values", ctypes.POINTER(ctypes.c_uint32))]


drm.drmModeGetPlaneResources.restype = ctypes.POINTER(PlaneRes)
drm.drmModeObjectGetProperties.restype = ctypes.POINTER(ObjProps)
drm.drmModeGetProperty.restype = ctypes.POINTER(Prop)

class Blob(ctypes.Structure):
    _fields_ = [("length", ctypes.c_uint32), ("data", ctypes.c_void_p)]


drm.drmModeGetPropertyBlob.restype = ctypes.POINTER(Blob)


def plane_formats(blob_id):
    """The fourcc codes of an IN_FORMATS blob (struct drm_format_modifier_blob: version, flags, count_formats, formats_offset)."""
    blob = drm.drmModeGetPropertyBlob(fd, blob_id)
    if not blob:
        return []
    raw = ctypes.string_at(blob.contents.data, blob.contents.length)
    count = int.from_bytes(raw[8:12], "little")
    offset = int.from_bytes(raw[12:16], "little")
    return [raw[offset + 4 * i:offset + 4 * i + 4].decode("ascii", "replace") for i in range(count)]


wanted = {int(a) for a in sys.argv[1:]}
planes = drm.drmModeGetPlaneResources(fd).contents
for i in range(planes.count_planes):
    plane_id = planes.planes[i]
    if wanted and plane_id not in wanted:
        continue
    props = drm.drmModeObjectGetProperties(fd, plane_id, 0xEEEEEEEE).contents  # DRM_MODE_OBJECT_PLANE
    print("plane", plane_id)
    for j in range(props.count_props):
        prop = drm.drmModeGetProperty(fd, props.props[j]).contents
        enums = ",".join("%s=%d" % (prop.enums[k].name.decode(), prop.enums[k].value) for k in range(prop.count_enums))
        # a range property lists its minimum and maximum; an immutable one cannot be set
        limits = " range=%d..%d" % (prop.values[0], prop.values[1]) if prop.flags & 2 and prop.count_values >= 2 else ""
        immutable = " immutable" if prop.flags & 4 else ""
        print("  %-24s id=%-4d value=%-12d %s%s%s" % (prop.name.decode(), prop.prop_id, props.prop_values[j], enums, limits, immutable))
        if prop.name == b"IN_FORMATS":
            print("    formats:", " ".join(plane_formats(props.prop_values[j])))
