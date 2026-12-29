"""Where do RE0 Fusion Fix's byte patterns land, and do they touch our patch sites?

Usage: python -I ff_overlap.py <dump> <ff source dir> <addresses.rs> <doors.rs>
"""
import os
import re
import sys

BASE = 0x401000
dump = open(sys.argv[1], 'rb').read()
src_dir = sys.argv[2]

pats = []
for name in sorted(os.listdir(src_dir)):
    if not name.endswith('.ixx') and not name.endswith('.cpp'):
        continue
    text = open(os.path.join(src_dir, name), encoding='utf-8', errors='replace').read()
    for m in re.finditer(r'pattern\(\s*(?:[^,"]*,\s*)?(?:[^,"]*,\s*)?"([0-9A-F? ]+)"', text):
        line = text.count('\n', 0, m.start()) + 1
        pats.append((name, line, m.group(1)))


def to_regex(p):
    out = b''
    for tok in p.split():
        out += b'.' if tok == '?' else re.escape(bytes([int(tok, 16)]))
    return re.compile(out, re.S)


ours = set()
for path in sys.argv[3:]:
    for m in re.finditer(r'0x([0-9A-Fa-f_]{6,10})', open(path, encoding='utf-8').read()):
        v = int(m.group(1).replace('_', ''), 16)
        if BASE <= v < BASE + len(dump):
            ours.add(v)

for name, line, p in pats:
    rx = to_regex(p)
    hits = [BASE + m.start() for m in rx.finditer(dump)]
    size = len(p.split())
    near = sorted({o for h in hits for o in ours if h - 16 <= o < h + size + 16})
    print('%-18s %4d  %d hit(s) %s  len %d%s' % (
        name, line, len(hits), ' '.join('0x%08X' % h for h in hits[:3]), size,
        ('   <-- near ours: ' + ' '.join('0x%08X' % o for o in near)) if near else ''))
