"""Lists what is inside MT Framework .arc files. Reads only; writes nothing.

Usage: python -I arc_list.py <arc> [<arc> ...]
"""
import struct
import sys
import zlib

for path in sys.argv[1:]:
    d = open(path, 'rb').read()
    if d[:4] != b'ARC\0':
        print(path, ': not an ARC (magic %r)' % d[:4])
        continue
    version, count = struct.unpack_from('<HH', d, 4)
    print('%s: version %d, %d entries, %d bytes' % (path.split(chr(92))[-1], version, count, len(d)))
    for i in range(count):
        off = 8 + i * 80
        name = d[off:off + 64].split(b'\0')[0].decode('ascii', 'replace')
        kind, csize, size, where = struct.unpack_from('<IIII', d, off + 64)
        size &= 0x1FFFFFFF
        head = b''
        try:
            head = zlib.decompress(d[where:where + csize])[:8]
        except zlib.error:
            head = d[where:where + 8]
        print('   %08X  %8d  %-10r  %s' % (kind, size, head[:4], name))
