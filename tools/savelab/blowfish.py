"""Blowfish, as the game uses it for its save file.

The tables are not shipped here: they are read out of the player's own copy
of the executable, where they sit unencrypted in `.rdata`. Standard Blowfish
otherwise; what is specific to the game is the byte order of each half block,
which `Cipher` takes as a parameter so the right one can be found by trying.
"""

import struct

P_FIRST = struct.pack('<4I', 0x243F6A88, 0x85A308D3, 0x13198A2E, 0x03707344)


def tables_from_exe(exe: bytes):
    """The initial P-array and S-boxes, located by the first words of pi."""
    at = exe.find(P_FIRST)
    if at < 0:
        raise ValueError('Blowfish tables not found in the executable')
    p = list(struct.unpack_from('<18I', exe, at))
    s = [list(struct.unpack_from('<256I', exe, at + 72 + box * 1024)) for box in range(4)]
    if s[0][0] != 0xD1310BA6:
        raise ValueError('S-boxes do not follow the P-array where expected')
    return p, s


class Cipher:
    def __init__(self, key: bytes, tables, little_endian_blocks: bool):
        p, s = tables
        self.p = list(p)
        self.s = [list(box) for box in s]
        self.fmt = '<2I' if little_endian_blocks else '>2I'

        j = 0
        for i in range(18):
            word = 0
            for _ in range(4):
                word = ((word << 8) | key[j]) & 0xFFFFFFFF
                j = (j + 1) % len(key)
            self.p[i] ^= word

        left = right = 0
        for i in range(0, 18, 2):
            left, right = self._encrypt(left, right)
            self.p[i], self.p[i + 1] = left, right
        for box in range(4):
            for i in range(0, 256, 2):
                left, right = self._encrypt(left, right)
                self.s[box][i], self.s[box][i + 1] = left, right

    def _f(self, x):
        s = self.s
        return ((((s[0][x >> 24] + s[1][(x >> 16) & 0xFF]) & 0xFFFFFFFF) ^ s[2][(x >> 8) & 0xFF])
                + s[3][x & 0xFF]) & 0xFFFFFFFF

    def _encrypt(self, left, right):
        p = self.p
        for i in range(16):
            left ^= p[i]
            right ^= self._f(left)
            left, right = right, left
        left, right = right, left
        return left ^ p[17], right ^ p[16]

    def _decrypt(self, left, right):
        p = self.p
        for i in range(17, 1, -1):
            left ^= p[i]
            right ^= self._f(left)
            left, right = right, left
        left, right = right, left
        return left ^ p[0], right ^ p[1]

    def _run(self, data: bytes, block) -> bytes:
        if len(data) % 8:
            raise ValueError('length is not a whole number of 8-byte blocks')
        out = bytearray(len(data))
        unpack, pack, fmt = struct.unpack_from, struct.pack_into, self.fmt
        for at in range(0, len(data), 8):
            left, right = unpack(fmt, data, at)
            pack(fmt, out, at, *block(left, right))
        return bytes(out)

    def decrypt(self, data: bytes) -> bytes:
        return self._run(data, self._decrypt)

    def encrypt(self, data: bytes) -> bytes:
        return self._run(data, self._encrypt)
