"""re0save - reads, edits and swaps Resident Evil 0 HD save files.

For building test scenarios: looking inside a save, changing what a character
carries, moving a slot from one file to another, and swapping the live save
for a prepared one and back.

    python tools\\savelab\\re0save.py info                      the live save
    python tools\\savelab\\re0save.py info FILE --side SIDEFILE
    python tools\\savelab\\re0save.py decrypt FILE OUT
    python tools\\savelab\\re0save.py encrypt PLAIN OUT
    python tools\\savelab\\re0save.py set FILE --slot 0 --bag second --index 4 --id 6 --count 7 --out NEW
    python tools\\savelab\\re0save.py copy-slot SRC 3 DST 0 --out NEW
    python tools\\savelab\\re0save.py diff A B --slot 0
    python tools\\savelab\\re0save.py side SIDEFILE
    python tools\\savelab\\re0save.py sets list | stash NAME | use NAME | restore

Nothing here writes over a file it was given: every edit goes to `--out`, and
`sets` is the only command that touches the live save, after copying it away.

# The file

`data0.bin` is Blowfish in ECB mode over the whole file, eight-byte blocks
with each half read little-endian. The key is a 32-character string the game
hands to its save manager (`push 0x00CE7938; call 0x008B3CF0`); it is read
from the player's own executable here and never stored in this repository.

Decrypted:

    +0x00  u32  1
    +0x04  u32  1
    +0x08  u32  bytes in the offset table (0x58: 22 entries)
    +0x0C  20   SHA-1 of everything from +0x40, as five little-endian words
    +0x20  u32  bytes from +0x40 to the end
    +0x40  u32[22]  offset of each object, from the start of the file

Each object is `u32 name hash, u32 0xC, u32 size, u32 0`, then `size` bytes.
The objects are sorted by hash, which is why the slots are not in order.
Twenty of them are save slots, 0x1C850 bytes each; the hash is CRC-32 of a
name ending in the slot number without padding. The other two are small.

Inside a slot, what this tool knows:

    +0x1C78C  first bag (the +0x20 one): six items of (i32 id, i32 count),
              then the personal item, then the equipped index
    +0x1C7C8  second bag (the +0x60 one), same shape

That is 60 bytes per bag, not the 64 it has in memory: the leading field is
not stored between them.
"""

import argparse
import hashlib
import os
import shutil
import struct
import subprocess
import sys
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import blowfish  # noqa: E402

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

BUILD = b'MasterRelease Jan 28 2025 16:45:59'
KEY_VA = 0x00CE7938

GAME_DIR = r'D:\SteamLibrary\steamapps\common\Resident Evil 0'
EXE_CANDIDATES = [os.path.join(REPO, 'work', 're0hd.exe'), os.path.join(GAME_DIR, 're0hd.exe')]
SIDE_FILE = os.path.join(GAME_DIR, 're0inv_saves.bin')
SETS_DIR = os.path.join(REPO, 'backups', 'savesets')

HEADER = 0x40
SLOT_SIZE = 0x1C850
OBJECT_HEADER = 16

# CRC-32 of each slot's name, in slot order. Slots 0 and 1 were matched against
# saves whose contents were known; the rest follow from the CRC of a name that
# ends in the unpadded slot number, and every predicted value is in the file.
SLOT_HASHES = [
    0x16AEC1DF, 0x61A9F149, 0xF8A0A0F3, 0x8FA79065, 0x11C305C6,
    0x66C43550, 0xFFCD64EA, 0x88CA547C, 0x187549ED, 0x6F72797B,
    0x29B86069, 0x5EBF50FF, 0xC7B60145, 0xB0B131D3, 0x2ED5A470,
    0x59D294E6, 0xC0DBC55C, 0xB7DCF5CA, 0x2763E85B, 0x5064D8CD,
]

BAG_SLOTS = 6
BAGS = {'first': 0x1C78C, 'second': 0x1C7C8}
BAG_PERSONAL = BAG_SLOTS * 8
BAG_EQUIPPED = BAG_PERSONAL + 8
BAG_BYTES = BAG_EQUIPPED + 4

TWO_SLOT = {5, 6, 7, 8, 9, 11, 12, 23, 104}
FILLER = 180


def fail(message):
    print('error: ' + message, file=sys.stderr)
    sys.exit(1)


# --- The cipher ---

def find_exe(explicit):
    for path in ([explicit] if explicit else EXE_CANDIDATES):
        if path and os.path.exists(path):
            return path
    fail('re0hd.exe not found; pass --exe')


def read_key(exe):
    """The save key, read out of the executable's own data."""
    if BUILD not in exe:
        fail('this executable is not the supported build; the key address is only known for ' + BUILD.decode())

    pe = struct.unpack_from('<I', exe, 0x3C)[0]
    sections = struct.unpack_from('<H', exe, pe + 6)[0]
    optional = struct.unpack_from('<H', exe, pe + 20)[0]
    base = struct.unpack_from('<I', exe, pe + 24 + 28)[0]

    for index in range(sections):
        at = pe + 24 + optional + index * 40
        _, address, raw_size, raw = struct.unpack_from('<IIII', exe, at + 8)
        if base + address <= KEY_VA < base + address + raw_size:
            start = raw + (KEY_VA - base - address)
            return exe[start:exe.index(b'\0', start)]

    fail('the key address is not inside any section of this executable')


_CIPHER = None


def cipher(args):
    global _CIPHER
    if _CIPHER is None:
        with open(find_exe(getattr(args, 'exe', None)), 'rb') as handle:
            exe = handle.read()
        _CIPHER = blowfish.Cipher(read_key(exe), blowfish.tables_from_exe(exe), True)
    return _CIPHER


def checksum(plain):
    digest = hashlib.sha1(plain[HEADER:]).digest()
    return b''.join(digest[i:i + 4][::-1] for i in range(0, 20, 4))


# --- The container ---

class Save:
    def __init__(self, plain):
        self.plain = bytearray(plain)

        if len(self.plain) < HEADER + 4:
            fail('too short to be a save file')

        table_bytes = struct.unpack_from('<I', self.plain, 0x08)[0]
        if struct.unpack_from('<II', self.plain, 0)[0:2] != (1, 1) or table_bytes % 4 or table_bytes > 0x400:
            fail('this does not decrypt to a save file (wrong key, or not data0.bin)')

        offsets = list(struct.unpack_from('<%dI' % (table_bytes // 4), self.plain, HEADER))
        self.objects = {}
        for offset in offsets:
            name, _, size, _ = struct.unpack_from('<IIII', self.plain, offset)
            self.objects[name] = (offset + OBJECT_HEADER, size)

    @property
    def checksum_ok(self):
        return bytes(self.plain[0x0C:0x20]) == checksum(self.plain)

    def slot_offset(self, slot):
        if not 0 <= slot < len(SLOT_HASHES):
            fail('slots are numbered 0 to 19')
        entry = self.objects.get(SLOT_HASHES[slot])
        if entry is None or entry[1] != SLOT_SIZE:
            fail('slot %d is not in this file where expected' % slot)
        return entry[0]

    def slot(self, slot):
        at = self.slot_offset(slot)
        return bytes(self.plain[at:at + SLOT_SIZE])

    def put_slot(self, slot, data):
        if len(data) != SLOT_SIZE:
            fail('a slot is exactly 0x%X bytes' % SLOT_SIZE)
        at = self.slot_offset(slot)
        self.plain[at:at + SLOT_SIZE] = data

    def sealed(self):
        """The plain bytes with the checksum brought up to date."""
        self.plain[0x0C:0x20] = checksum(self.plain)
        return bytes(self.plain)


def load(path, args):
    with open(path, 'rb') as handle:
        raw = handle.read()
    if len(raw) % 8:
        fail('%s is not a whole number of 8-byte blocks' % path)
    return Save(cipher(args).decrypt(raw))


def store(save, path, args):
    if os.path.exists(path):
        fail('%s already exists; this tool does not overwrite' % path)
    with open(path, 'wb') as handle:
        handle.write(cipher(args).encrypt(save.sealed()))
    print('wrote', path)


# --- Bags ---

def read_bag(slot_data, which):
    at = BAGS[which]
    items = [struct.unpack_from('<ii', slot_data, at + i * 8) for i in range(BAG_SLOTS)]
    personal = struct.unpack_from('<ii', slot_data, at + BAG_PERSONAL)
    equipped = struct.unpack_from('<i', slot_data, at + BAG_EQUIPPED)[0]
    return items, personal, equipped


def show_items(items):
    return ' '.join('.' if (i, c) == (0, 0) else '%dx%d' % (i, c) for i, c in items)


def slot_is_used(slot_data):
    """An empty slot has zeros where a used one names where it was saved."""
    return any(slot_data[4:8])


def bag_problems(items):
    """What the game's own rules would object to."""
    problems = []
    for index, (item, _) in enumerate(items):
        if item in TWO_SLOT:
            if index % 2:
                problems.append('two-slot item %d starts at odd index %d' % (item, index))
            elif index + 1 >= len(items) or items[index + 1][0] != FILLER:
                problems.append('two-slot item %d at %d is not followed by the filler' % (item, index))
        if item == FILLER and (index % 2 == 0 or items[index - 1][0] not in TWO_SLOT):
            problems.append('filler at %d has no two-slot item before it' % index)
    return problems


# --- The mod's side file ---

def read_side(path):
    with open(path, 'rb') as handle:
        data = handle.read()
    if data[:6] != b'RE0INV':
        fail('%s is not a side file of this mod' % path)

    version, count, crc = struct.unpack_from('<HII', data, 6)
    body = data[16:]
    if zlib.crc32(body) & 0xFFFFFFFF != crc:
        fail('%s fails its own checksum' % path)

    at = 0

    def items(number):
        nonlocal at
        out = [struct.unpack_from('<ii', body, at + i * 8) for i in range(number)]
        at += number * 8
        return out

    records = []
    for _ in range(count):
        slot, stores = body[at], body[at + 1]
        box_length = struct.unpack_from('<H', body, at + 2)[0]
        at += 4
        box = items(box_length)
        bags = []
        for _ in range(stores):
            offset, position, length = struct.unpack_from('<IHH', body, at)
            at += 8
            bags.append({'offset': offset, 'position': position, 'items': items(length)})
        records.append({'slot': slot, 'box': box, 'bags': bags})

    return version, records


def write_side(path, version, records):
    body = bytearray()
    for record in records:
        body += struct.pack('<BBH', record['slot'], len(record['bags']), len(record['box']))
        for item in record['box']:
            body += struct.pack('<ii', *item)
        for bag in record['bags']:
            body += struct.pack('<IHH', bag['offset'], bag['position'], len(bag['items']))
            for item in bag['items']:
                body += struct.pack('<ii', *item)

    if os.path.exists(path):
        fail('%s already exists; this tool does not overwrite' % path)
    with open(path, 'wb') as handle:
        handle.write(b'RE0INV' + struct.pack('<HII', version, len(records), zlib.crc32(body) & 0xFFFFFFFF) + body)
    print('wrote', path)


def show_side(records):
    for record in sorted(records, key=lambda r: r['slot']):
        print('slot %d: box [%d] %s' % (record['slot'], len(record['box']), show_items(record['box'])))
        for bag in record['bags']:
            name = {0x20: 'first', 0x60: 'second'}.get(bag['offset'], '+0x%X' % bag['offset'])
            print('   %-6s saved six at index %d  [%d] %s' % (name, bag['position'], len(bag['items']), show_items(bag['items'])))
            for problem in bag_problems(bag['items']):
                print('          ! ' + problem)


# --- Commands ---

def live_save():
    root = os.path.join(os.environ.get('ProgramFiles(x86)', r'C:\Program Files (x86)'), 'Steam', 'userdata')
    found = []
    if os.path.isdir(root):
        for user in os.listdir(root):
            path = os.path.join(root, user, '339340', 'remote', 'data0.bin')
            if os.path.exists(path):
                found.append(path)
    if len(found) != 1:
        fail('expected exactly one live save under %s, found %d; pass the file' % (root, len(found)))
    return found[0]


def cmd_info(args):
    path = args.file or live_save()
    save = load(path, args)
    print('%s: %d bytes, checksum %s, %d objects' % (path, len(save.plain), 'ok' if save.checksum_ok else 'WRONG', len(save.objects)))

    side = {}
    side_path = args.side or (SIDE_FILE if not args.file and os.path.exists(SIDE_FILE) else None)
    if side_path:
        side = {record['slot']: record for record in read_side(side_path)[1]}

    for slot in range(len(SLOT_HASHES)):
        data = save.slot(slot)
        if not slot_is_used(data):
            continue

        print('slot %d  header %s' % (slot, data[4:16].hex(' ')))
        for which in ('first', 'second'):
            items, personal, equipped = read_bag(data, which)
            print('   %-6s %s   personal %dx%d   equipped %d' % (which, show_items(items), personal[0], personal[1], equipped))
            for problem in bag_problems(items):
                print('          ! ' + problem)

        record = side.get(slot)
        if record:
            print('   mod record: box %s' % show_items(record['box']))
            for bag in record['bags']:
                name = {0x20: 'first', 0x60: 'second'}.get(bag['offset'], '+0x%X' % bag['offset'])
                six = bag['items'][bag['position']:bag['position'] + BAG_SLOTS]
                six += [(0, 0)] * (BAG_SLOTS - len(six))
                saved = read_bag(data, name)[0] if name in BAGS else None
                verdict = 'matches the save' if saved == six else 'DOES NOT MATCH the save'
                print('      %-6s at %d: %s   (%s)' % (name, bag['position'], show_items(bag['items']), verdict))


def cmd_decrypt(args):
    save = load(args.file, args)
    if os.path.exists(args.out):
        fail('%s already exists' % args.out)
    with open(args.out, 'wb') as handle:
        handle.write(bytes(save.plain))
    print('wrote %s; checksum %s' % (args.out, 'ok' if save.checksum_ok else 'WRONG'))


def cmd_encrypt(args):
    with open(args.file, 'rb') as handle:
        save = Save(handle.read())
    store(save, args.out, args)


def cmd_set(args):
    save = load(args.file, args)
    data = bytearray(save.slot(args.slot))
    at = BAGS[args.bag]

    if args.index is not None:
        if not 0 <= args.index < BAG_SLOTS:
            fail('a bag in the save has slots 0 to 5; the rest live in the mod\'s side file')
        struct.pack_into('<ii', data, at + args.index * 8, args.id, args.count)
    if args.equipped is not None:
        struct.pack_into('<i', data, at + BAG_EQUIPPED, args.equipped)

    for problem in bag_problems(read_bag(data, args.bag)[0]):
        print('warning: ' + problem)

    save.put_slot(args.slot, bytes(data))
    store(save, args.out, args)


def cmd_copy_slot(args):
    source = load(args.source, args)
    target = load(args.target, args)
    target.put_slot(args.to_slot, source.slot(args.from_slot))
    store(target, args.out, args)


def cmd_diff(args):
    a = load(args.a, args).slot(args.slot)
    b = load(args.b, args).slot(args.slot)

    runs, start = [], None
    for index in range(SLOT_SIZE):
        if a[index] != b[index]:
            if start is None:
                start = index
            last = index
        elif start is not None and index - last > 4:
            runs.append((start, last + 1))
            start = None
    if start is not None:
        runs.append((start, last + 1))

    print('%d differing run(s) in slot %d' % (len(runs), args.slot))
    for begin, end in runs[:args.limit]:
        print('+0x%05X..+0x%05X  %s  ->  %s' % (begin, end, a[begin:end][:24].hex(' '), b[begin:end][:24].hex(' ')))


def cmd_side(args):
    version, records = read_side(args.file)
    print('%s: format %d, %d record(s)' % (args.file, version, len(records)))
    show_side(records)


def cmd_side_set(args):
    version, records = read_side(args.file)
    record = next((r for r in records if r['slot'] == args.slot), None)
    if record is None:
        fail('no record for slot %d in that file' % args.slot)

    if args.bag == 'box':
        items = record['box']
    else:
        offset = {'first': 0x20, 'second': 0x60}[args.bag]
        bag = next((b for b in record['bags'] if b['offset'] == offset), None)
        if bag is None:
            fail('the record has no %s bag' % args.bag)
        items = bag['items']
        visible = range(bag['position'], bag['position'] + BAG_SLOTS)
        if args.index in visible and not args.with_save:
            fail('index %d is one of the six the game itself saved; change that in the save with `set`, '
                 'or the record will no longer match and the mod will ignore it' % args.index)

    if not 0 <= args.index < len(items):
        fail('index out of range: this store has %d slots' % len(items))

    items[args.index] = (args.id, args.count)
    for problem in bag_problems(items):
        print('warning: ' + problem)

    write_side(args.out, version, records)


def game_running():
    out = subprocess.run(['tasklist', '/FI', 'IMAGENAME eq re0hd.exe'], capture_output=True, text=True).stdout
    return 're0hd.exe' in out


def sha256(path):
    with open(path, 'rb') as handle:
        return hashlib.sha256(handle.read()).hexdigest()


def cmd_sets(args):
    os.makedirs(SETS_DIR, exist_ok=True)
    live = live_save()
    original = os.path.join(SETS_DIR, '_original')

    def copy_live_to(folder):
        os.makedirs(folder)
        shutil.copy2(live, os.path.join(folder, 'data0.bin'))
        if os.path.exists(SIDE_FILE):
            shutil.copy2(SIDE_FILE, os.path.join(folder, 're0inv_saves.bin'))

    def install_from(folder):
        shutil.copy2(os.path.join(folder, 'data0.bin'), live)
        side = os.path.join(folder, 're0inv_saves.bin')
        if os.path.exists(side):
            shutil.copy2(side, SIDE_FILE)
        elif os.path.exists(SIDE_FILE):
            os.remove(SIDE_FILE)

    if args.action == 'list':
        for name in sorted(os.listdir(SETS_DIR)):
            folder = os.path.join(SETS_DIR, name)
            if os.path.isdir(folder):
                stamp = time.strftime('%Y-%m-%d %H:%M', time.localtime(os.path.getmtime(folder)))
                print('%-28s %s%s' % (name, stamp, '  <- the save to go back to' if name == '_original' else ''))
        print('live save: %s  sha256 %s' % (live, sha256(live)[:16]))
        return

    if game_running():
        fail('close the game first; it rewrites the save on exit and Steam syncs it')

    if args.action == 'stash':
        folder = os.path.join(SETS_DIR, args.name)
        if os.path.exists(folder):
            fail('a set called %s already exists' % args.name)
        copy_live_to(folder)
        print('stashed the live save as', args.name)

    elif args.action == 'use':
        folder = os.path.join(SETS_DIR, args.name)
        if not os.path.exists(os.path.join(folder, 'data0.bin')):
            fail('no set called %s' % args.name)
        if not os.path.exists(original):
            copy_live_to(original)
            print('kept the live save as _original')
        install_from(folder)
        print('now using %s; `sets restore` puts the original back' % args.name)

    elif args.action == 'restore':
        if not os.path.exists(original):
            fail('nothing to restore: no set has been used')
        install_from(original)
        kept = os.path.join(SETS_DIR, '_original-restored-' + time.strftime('%Y%m%d-%H%M%S'))
        os.rename(original, kept)
        print('original save restored (sha256 %s); its copy is kept as %s' % (sha256(live)[:16], os.path.basename(kept)))


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('--exe', help='re0hd.exe to read the key and tables from')
    commands = parser.add_subparsers(dest='command', required=True)

    p = commands.add_parser('info', help='what each used slot holds')
    p.add_argument('file', nargs='?')
    p.add_argument('--side', help="the mod's side file, to compare against")
    p.set_defaults(run=cmd_info)

    p = commands.add_parser('decrypt')
    p.add_argument('file')
    p.add_argument('out')
    p.set_defaults(run=cmd_decrypt)

    p = commands.add_parser('encrypt', help='seal and encrypt a decrypted file')
    p.add_argument('file')
    p.add_argument('out')
    p.set_defaults(run=cmd_encrypt)

    p = commands.add_parser('set', help='change one of the six slots the game saves, or the equipped index')
    p.add_argument('file')
    p.add_argument('--slot', type=int, required=True)
    p.add_argument('--bag', choices=sorted(BAGS), required=True)
    p.add_argument('--index', type=int)
    p.add_argument('--id', type=int, default=0)
    p.add_argument('--count', type=int, default=0)
    p.add_argument('--equipped', type=int)
    p.add_argument('--out', required=True)
    p.set_defaults(run=cmd_set)

    p = commands.add_parser('copy-slot', help='put a slot of one file into another')
    p.add_argument('source')
    p.add_argument('from_slot', type=int)
    p.add_argument('target')
    p.add_argument('to_slot', type=int)
    p.add_argument('--out', required=True)
    p.set_defaults(run=cmd_copy_slot)

    p = commands.add_parser('diff', help='where one slot differs between two files')
    p.add_argument('a')
    p.add_argument('b')
    p.add_argument('--slot', type=int, required=True)
    p.add_argument('--limit', type=int, default=80)
    p.set_defaults(run=cmd_diff)

    p = commands.add_parser('side', help="decode the mod's side file")
    p.add_argument('file')
    p.set_defaults(run=cmd_side)

    p = commands.add_parser('side-set', help="change a slot the mod keeps outside the game's six, or in the box")
    p.add_argument('file')
    p.add_argument('--slot', type=int, required=True)
    p.add_argument('--bag', choices=['first', 'second', 'box'], required=True)
    p.add_argument('--index', type=int, required=True)
    p.add_argument('--id', type=int, default=0)
    p.add_argument('--count', type=int, default=0)
    p.add_argument('--with-save', action='store_true',
                   help='allow one of the six the game saved: the same change is being made in the save with `set`')
    p.add_argument('--out', required=True)
    p.set_defaults(run=cmd_side_set)

    p = commands.add_parser('sets', help='swap the live save for a prepared one, and back')
    p.add_argument('action', choices=['list', 'stash', 'use', 'restore'])
    p.add_argument('name', nargs='?')
    p.set_defaults(run=cmd_sets)

    args = parser.parse_args()
    if args.command == 'sets' and args.action in ('stash', 'use') and not args.name:
        fail('give the set a name')
    args.run(args)


if __name__ == '__main__':
    main()
