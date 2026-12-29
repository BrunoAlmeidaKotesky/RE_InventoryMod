"""Static look at an MT Framework executable without running it.

Usage: python -I pe_recon.py <exe> <out strings file>

Prints sections with entropy (an encrypted .text shows ~8.0), the build stamp,
and writes every printable ASCII string of 4+ chars from the non-code sections
to the output file, one per line, for diffing between games.
"""
import math
import re
import struct
import sys

path, out = sys.argv[1], sys.argv[2]
d = open(path, 'rb').read()

pe = struct.unpack_from('<I', d, 0x3C)[0]
machine, nsec = struct.unpack_from('<HH', d, pe + 4)
opt_size = struct.unpack_from('<H', d, pe + 20)[0]
opt = pe + 24
image_base = struct.unpack_from('<I', d, opt + 28)[0]
dll_chars = struct.unpack_from('<H', d, opt + 70)[0]
print('machine 0x%04X  image base 0x%08X  ASLR %s' % (machine, image_base, bool(dll_chars & 0x40)))


def entropy(b):
    if not b:
        return 0.0
    counts = [0] * 256
    for x in b[:2_000_000]:
        counts[x] += 1
    n = min(len(b), 2_000_000)
    return -sum(c / n * math.log2(c / n) for c in counts if c)


sections = []
table = opt + opt_size
for i in range(nsec):
    name, vsize, va, rsize, raw = struct.unpack_from('<8sIIII', d, table + i * 40)
    name = name.rstrip(b'\0').decode('ascii', 'replace')
    chars = struct.unpack_from('<I', d, table + i * 40 + 36)[0]
    body = d[raw:raw + rsize]
    sections.append((name, va, vsize, raw, rsize, chars))
    print('%-8s va 0x%08X  vsize %9d  raw %9d  %s  entropy %.2f' % (
        name, image_base + va, vsize, rsize, 'X' if chars & 0x20000000 else '-', entropy(body)))

m = re.search(rb'MasterRelease [ -~]{5,40}', d)
print('build:', m.group(0).decode() if m else 'not found')

with open(out, 'w', encoding='ascii') as f:
    for name, va, vsize, raw, rsize, chars in sections:
        if chars & 0x20000000:
            continue
        body = d[raw:raw + rsize]
        for s in re.finditer(rb'[ -~]{4,}', body):
            f.write('%s\n' % s.group(0).decode('ascii'))
print('strings written to', out)
