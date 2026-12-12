#!/usr/bin/env python3
"""Prints Module.symvers lines for the given exported symbols, with the CRCs the running kernel's modules were
built against (the __versions section of every .ko under /usr/lib/kernel-overlays and /lib/modules).
Run on the box:  python3 module-crcs.py sym1 sym2 ...   Read-only."""
import glob, struct, sys

def versions(path):
    data = open(path, "rb").read()
    if data[:4] != b"\x7fELF" or data[4] != 2:
        return {}
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x3A)
    sections = []
    for i in range(shnum):
        name, typ, flags, addr, off, size = struct.unpack_from("<IIQQQQ", data, shoff + i * shentsize)
        sections.append((name, off, size))
    stroff = sections[shstrndx][1]
    for name, off, size in sections:
        end = data.index(b"\0", stroff + name)
        if data[stroff + name:end] == b"__versions":
            out = {}
            for pos in range(off, off + size, 64):
                crc, = struct.unpack_from("<Q", data, pos)
                sym = data[pos + 8:pos + 64].split(b"\0")[0].decode()
                out[sym] = crc & 0xffffffff
            return out
    return {}

wanted = set(sys.argv[1:])
found = {}
paths = glob.glob("/usr/lib/kernel-overlays/*/lib/modules/*/**/*.ko", recursive=True) + \
        glob.glob("/lib/modules/*/**/*.ko", recursive=True)
for path in sorted(set(paths)):
    for sym, crc in versions(path).items():
        if sym in wanted:
            if sym in found and found[sym] != crc:
                print("conflict", sym, hex(found[sym]), hex(crc), path, file=sys.stderr)
            found[sym] = crc
for sym in sorted(wanted):
    if sym in found:
        print("0x%08x\t%s\tvmlinux\tEXPORT_SYMBOL\t" % (found[sym], sym))
    else:
        print("missing", sym, file=sys.stderr)
