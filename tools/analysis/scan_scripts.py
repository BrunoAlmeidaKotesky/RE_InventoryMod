r"""Which rooms' event scripts use a script command with a given argument?

    python -I scan_scripts.py <game>\nativePC\arc\scene <command number> [<U2 argument>]

A room's script is the entry of type 0x714EC77C (`event\<room>`) inside
`scene\<room>.arc`. The reader takes each command as a big-endian word, so
command 146 with a two-byte argument 13 is the bytes `00 92 00 0D` (the
argument is big-endian too: that is how `EventProc` 13 was found). The other
byte order is counted as well and says so.

Reads only; nothing from the archives is written anywhere.
"""
import os
import struct
import sys
import zlib

EVENT = 0x714EC77C

scene, command = sys.argv[1], int(sys.argv[2])
argument = int(sys.argv[3]) if len(sys.argv) > 3 else None

needles = {}
head = struct.pack('>H', command)
if argument is None:
    needles['any'] = head
else:
    needles['big'] = head + struct.pack('>H', argument)
    needles['little'] = head + struct.pack('<H', argument)

found = {}
for name in sorted(os.listdir(scene)):
    if not name.endswith('.arc'):
        continue
    d = open(os.path.join(scene, name), 'rb').read()
    if d[:4] != b'ARC\0':
        continue
    count = struct.unpack_from('<H', d, 6)[0]
    for i in range(count):
        off = 8 + i * 80
        entry = d[off:off + 64].split(b'\0')[0].decode('ascii', 'replace')
        kind, csize, size, where = struct.unpack_from('<IIII', d, off + 64)
        if kind != EVENT:
            continue
        try:
            body = zlib.decompress(d[where:where + csize])
        except zlib.error:
            continue
        for order, needle in needles.items():
            # Commands are not aligned: EventProc 13 sits on odd offsets in
            # tr0f and tr21. So every offset counts, and a short needle (a
            # command with no argument given) will also match inside data.
            hits = [p for p in range(len(body) - len(needle) + 1) if body[p:p + len(needle)] == needle]
            if hits:
                found.setdefault(order, []).append((name[:-4], entry, len(hits)))

for order, rooms in found.items():
    print('%s-endian argument: %d room(s)' % (order, len(rooms)))
    print('  ' + '  '.join('%s(%d)' % (room, n) for room, _, n in rooms))
if not found:
    print('no room uses it')
