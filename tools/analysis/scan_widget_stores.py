"""Where does the inventory screen fill its widget pointers?

Looks for `mov [reg+disp32], eax` with disp in a range, inside a VA window,
and prints each with the bytes just before it (the push/call that produced eax).

Usage: python -I scan_widget_stores.py <dump> <lo disp hex> <hi disp hex> <va lo hex> <va hi hex>
"""
import struct
import sys

BASE = 0x401000
d = open(sys.argv[1], 'rb').read()
lo, hi = int(sys.argv[2], 16), int(sys.argv[3], 16)
va_lo, va_hi = int(sys.argv[4], 16), int(sys.argv[5], 16)

REG = ['eax', 'ecx', 'edx', 'ebx', 'esp', 'ebp', 'esi', 'edi']
hits = []
for off in range(va_lo - BASE, va_hi - BASE):
    if d[off] != 0x89:
        continue
    modrm = d[off + 1]
    if modrm >> 6 != 2 or (modrm & 7) == 4:
        continue
    disp = struct.unpack_from('<I', d, off + 2)[0]
    if lo <= disp <= hi:
        hits.append((BASE + off, REG[(modrm >> 3) & 7], REG[modrm & 7], disp))

for va, src, base, disp in hits:
    before = d[va - BASE - 24:va - BASE]
    print('0x%08X  mov [%s+0x%X], %s   before: %s' % (va, base, disp, src, before.hex(' ')))
print(len(hits), 'stores')
