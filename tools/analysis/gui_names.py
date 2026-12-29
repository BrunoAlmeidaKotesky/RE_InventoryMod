"""Prints the names stored inside an rGUI layout taken from an .arc.

Usage: python -I gui_names.py <arc> <entry name suffix>
Reads only. The layout is decompressed in memory and never written to disk.
"""
import re
import struct
import sys
import zlib

d = open(sys.argv[1], 'rb').read()
want = sys.argv[2]
count = struct.unpack_from('<H', d, 6)[0]
for i in range(count):
    off = 8 + i * 80
    name = d[off:off + 64].split(b'\0')[0].decode('ascii', 'replace')
    kind, csize, size, where = struct.unpack_from('<IIII', d, off + 64)
    if not name.endswith(want) or kind != 0x22948394:
        continue
    body = zlib.decompress(d[where:where + csize])
    print('%s: %d bytes, header %s' % (name, len(body), body[:32].hex(' ')))
    names = [m.group(0).decode('ascii') for m in re.finditer(rb'[A-Za-z_][A-Za-z0-9_\\\.]{2,}', body)]
    seen = []
    for n in names:
        if n not in seen:
            seen.append(n)
    print('%d distinct names' % len(seen))
    print('  '.join(seen))
