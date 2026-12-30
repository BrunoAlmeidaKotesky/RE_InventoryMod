# Game internals

What is known about Resident Evil 0 HD Remaster's inventory subsystem, and how
each fact was established. Every address here is a runtime virtual address for
one specific build; nothing is assumed to carry across builds.

Supported build: `MasterRelease Jan 28 2025 16:45:59`.

---

## The executable

| Property | Value |
|---|---|
| Architecture | x86, 32-bit (`IMAGE_FILE_MACHINE_I386`) |
| Image base | `0x00400000` |
| Size of image | `0x00A66000` |
| ASLR (`DYNAMIC_BASE`) | **not set** |
| Engine | MT Framework |
| Original build path | `D:\BH0_PC_KANTAIJI\Game\` |

Sections:

| Name | Virtual address | Virtual size | Flags |
|---|---|---|---|
| `.text` | `0x00401000` | `0x008AF88B` | read, execute |
| `.rdata` | `0x00CB1000` | `0x000B8A80` | read |
| `.data` | `0x00D6A000` | `0x000CB778` | read, write |
| `.rsrc` | `0x00E36000` | `0x000012F8` | read |
| `.bind` | `0x00E38000` | `0x0002D7D0` | read, execute |

Because ASLR is disabled, the module always loads at `0x00400000` and absolute
addresses are valid at runtime without rebasing. This mod still prefers pattern
scanning over literal addresses, since a game update invalidates addresses but
usually not byte patterns.

### `.text` is encrypted on disk

The `.bind` section is the Steam DRM stub, and the executable's entry point
lives inside it. The stub decrypts `.text` in memory and only then transfers
control to the game's real entry point.

Consequences:

- Loading `re0hd.exe` from disk into a disassembler yields noise for all code.
- Pattern scanning against the on-disk file is impossible.
- `.rdata` and `.data` are **not** encrypted; string constants are readable
  straight from the file.

Anything that needs to read code must therefore run inside the live process,
after the stub has finished. This mod obtains a copy by dumping the code
section from its own address space at startup.

Detecting that the decryption has happened is straightforward: MSVC pads the
space between functions with `int3` (`0xCC`), so real code contains thousands
of `CC CC CC CC` runs while high-entropy ciphertext contains effectively none.

---

## Inventory data structures

Offsets and sizes below are confirmed against this build's own code; see
"Confirmed layout". What the fields hold at runtime has not been observed in a
live process yet.

```
Item            8 bytes
  +0x00  i32   item id
  +0x04  i32   count

Bag            64 bytes
  +0x00  i32   unknown
  +0x04  Item[6]        the six visible slots
  +0x34  Item           personal item
  +0x3C  i32            equipped item index
```

### Two-slot items

Some items occupy two inventory slots. The second slot holds a filler entry
with item id `180`.

| Id | Item |
|---|---|
| 5 | hunting gun |
| 6 | shotgun |
| 7 | grenade launcher, grenade rounds |
| 8 | grenade launcher, flame rounds |
| 9 | grenade launcher, acid rounds |
| 11 | sub-machine gun |
| 12 | invalid weapon, no name, icon or model |
| 23 | rocket launcher |
| 104 | hookshot |

This is the single biggest constraint on the design:

- The inventory is addressed as rows of two.
- A two-slot item may only start at an even index, and must be followed by the
  filler.
- The filler may only appear at an odd index.
- **Any slot count must be even.**

---

## Known functions

All three accessors below live in the same neighbourhood, `0x004DA000`-`0x004DE100`,
which appears to be the inventory module.

### `0x004DC8B0` — character bag accessor

```asm
mov  eax, [esp+4]        ; character id
cmp  eax, 1
je   .bag_a
cmp  eax, 2
je   .bag_a
cmp  eax, 3
je   .bag_a
cmp  eax, 5
je   .bag_b
cmp  eax, 7
je   .bag_b
xor  eax, eax            ; unknown id -> null
ret  4
.bag_b:
lea  eax, [ecx+0x60]
ret  4
.bag_a:
lea  eax, [ecx+0x20]
ret  4
```

A `__thiscall` taking one stack argument. It returns a pointer *into its own
object*: character ids 1, 2 and 3 map to the bag at `+0x20`, ids 5 and 7 to the
bag at `+0x60`.

`0x60 - 0x20 = 0x40` = 64 bytes, exactly one `Bag`. **Both characters' bags are
inline, adjacent fields of the same parent object**, not separately allocated
buffers.

### `0x0050DC70` — accessor wrapper

Dereferences a global `tsl::optional` at `0x00DCBF44`, asserting that it is
initialised, then calls through with the same `this`. The assertion strings in
`.rdata` are `is_initialized()` and
`D:\BH0_PC_KANTAIJI\Game\lib\tsl/optional.h` at line 395.

Global worth investigating: `0x00DCBF44`.

---

## Design consequence

The two bags being adjacent inline fields rules out growing either one in place.
The options that remain, and the reasoning that picked between them, are in
[architecture.md](architecture.md).

---

## Confirmed layout

The layout above was originally taken from third-party notes. It is now
confirmed against this build's own code.

### `0x004DB2F0` — equip item

```asm
mov  esi, [esp+0x10]              ; index argument
cmp  esi, 0xFFFFFFFF
je   .unequip
cmp  esi, 6                       ; capacity check, guards the array assert
jb   .in_range
  push <tsl/array.h strings>
  call assert
.in_range:
mov  ebx, [edi+esi*8+4]           ; items[index].id
...
mov  [edi+0x3C], esi              ; equipped index = index
ret  4
.unequip:
mov  dword ptr [edi+0x3C], -1     ; -1 means nothing equipped
ret  4
```

`[edi + index*8 + 4]` puts the array at `+0x04` with an 8-byte stride, and
`[edi+0x3C]` is the equipped index, whose empty value is `-1`.

### `0x0057F5A0` — search the bag for an item

```asm
call 0x004DCA00                   ; bag of the current character
mov  edi, eax
add  edi, 4                       ; skip the leading field, land on items[0]
xor  esi, esi
.loop:
cmp  dword ptr [ebx], 3           ; items[i].id == 3 ?
je   .found
inc  esi
add  ebx, 8                       ; next item
cmp  esi, 6
jb   .loop
```

`add edi, 4` reaching `items[0]` confirms the leading 4-byte field at `+0x00`,
and the loop confirms both the stride and the count.

This is also the clearest example of what the sliding-window design has to work
around: the function answers "does the player hold item 3?" by walking the six
entries the game can see. With a larger backing store behind that window, an
item held outside the window makes this answer no.

### `0x004DCA00` — bag of the current character

Same `+0x20` / `+0x60` mapping as `0x004DC8B0`, but the character id comes from
a global (`0x00DCBF3C`) rather than an argument.

### Accessor summary

| Address | Character id from | Returns |
|---|---|---|
| `0x004DC8B0` | stack argument | `this+0x20` for ids 1, 2, 3; `this+0x60` for ids 5, 7 |
| `0x004DCA00` | global `0x00DCBF3C` | same mapping |
| `0x0050DC70` | wrapper over the above, via `tsl::optional` at `0x00DCBF44` | |

---

## Sites that index a six-element array

Found by searching for the inlined `tsl::array` bounds assert guarded by a
comparison against six. See [the analysis tool](analysis-tool.md) for how.

166 checks across 40 functions. They cluster:

| Range | Functions | Likely role |
|---|---|---|
| `0x004DA9A0` - `0x004DDFC0` | 24 | the inventory module itself |
| `0x005D97A0` - `0x005E7370` | 5 | inventory UI and drawing |
| `0x0061A630`, `0x0061B8E0` | 2 | 35 and 3 checks; shape suggests serialisation |
| `0x0057F5A0`, `0x005AF2C0` | 2 | gameplay queries against the bag |
| `0x0045B600` - `0x004B1800` | 7 | outside the inventory module, probably unrelated arrays |

Two functions dominate: `0x004DA9D0` with 27 checks and `0x004DC070` with 11,
both inside the inventory module. Those are the first to read in detail.

This count is an upper bound on the work, not a list of required hooks. A site
that reads one known slot keeps working unchanged under a sliding window; only
sites that walk the array need to consult the full store.

---

## The `Bag` method family

The functions that walk the item array are not scattered through the codebase.
They form a small family of `__thiscall` methods taking `Bag*` in `ecx`, all
living in the inventory module, and all shaped the same way:

```asm
lea  edi, [ecx+4]            ; items[0]
xor  esi, esi                ; index
.loop:
cmp  esi, 6                  ; capacity, guarding the inlined array assert
jb   .in_range
  push <tsl/array.h strings>
  call assert
.in_range:
...                          ; read items[index]
inc  esi
add  edi, 8
cmp  esi, 6
jb   .loop
```

| Address | Observed signature | Behaviour |
|---|---|---|
| `0x004DB440` | `(Bag*)` | index of the first empty slot, or `-1` |
| `0x004DB480` | `(Bag*)` | number of empty slots |
| `0x004DBD60` | `(Bag*, int)` | search by item id |
| `0x004DC300` | `(Bag*, record*)` | not a search: copies a 56-byte save record into the bag (six items, personal item, equipped index) |
| `0x004DC370` | `(Bag*, record*)` | the reverse: copies the bag out into a save record |
| `0x004DC070` | `(Bag*, id, amount)` | pours an amount of an item into the piles; see "Joining an existing pile" |
| `0x004DB1D0` | `(Bag*)` | is there ammunition for the equipped weapon; see "Reloading" |
| `0x004DB6B0` | `(Bag*)` | the reload itself; see "Reloading" |
| `0x004DA9D0` | `(…, out*)` | initialises three output indices to `-1`, six loops |

Two more sit outside the module and reach a bag through an accessor:
`0x0057F5A0` (equips the partner with handgun 3 or 4) and `0x005AF2C0` (total
count of an item for a character). See "Walks of the six that needed a hook".

`0x004DC300` and `0x004DC370` were listed here as searches until 2026-12-15;
read in full they compare nothing. They are called in pairs from
`0x004DDCE0` and `0x004DDDD0`, on the owner's own `+0x20` and `+0x60`, by the
slot load (`0x006127D0`) and the slot save (`0x006136D0`).

### Where the slot count is encoded

The capacity is not stored anywhere. It is an immediate operand, repeated at
every access, because `tsl::array`'s bounds assert is inlined at each use.

Counting the checks against six, by region:

| Region | Checks | Iterating |
|---|---|---|
| inventory module, `0x004DA9A0` - `0x004DDFC0` | 84 | 16 |
| inventory UI, `0x005D97A0` - `0x005E7370` | 23 | 2 |
| `0x0061A630`, `0x0061B8E0` | 38 | 2 |
| elsewhere | 21 | 7 |

Sites that read one slot keep working whatever the backing store is: they read
whichever slot the game can currently see. Sites that iterate do not — they walk
six entries and never learn about the rest.

---

## Confirmed in a running process

The layout above was read out of the disassembly. Hooking the two smallest bag
methods and logging what the game passed them confirms it against a live game.

`Bag::first_empty` observed during a new game, as the starting items are handed
out:

```
first_empty(0x2D895010) = 0  [0 0 0 0 0 0]
first_empty(0x2D895010) = 1  [4 0 0 0 0 0]
first_empty(0x2D895050) = 0  [0 0 0 0 0 0]
first_empty(0x2D895050) = 1  [3 0 0 0 0 0]
first_empty(0x2D895050) = 2  [3 2 0 0 0 0]
```

Two things follow.

The returned index tracks the slots filling up one at a time, so the array is
where the disassembly said it is, with the stride it said.

The two bag addresses are `0x2D895010` and `0x2D895050`, exactly `0x40` apart.
The parent object is therefore at `0x2D894FF0`, with its bags at `+0x20` and
`+0x60` — the same offsets the accessor produces with
`lea eax, [ecx+0x20]` and `lea eax, [ecx+0x60]`. Both characters' bags really
are adjacent inline fields of one object, in a running game and not only on
paper.

### What that means for the window

The index these methods return is used by the caller as a write target: the
game stores the incoming item at `bag->items[index]`.

A store larger than the bag therefore cannot simply answer with a store index.
Returning 6 or 7 — valid in the store, absent from the bag — makes the game
write past the array and over the personal item that follows it. That is silent
memory corruption, not a visible bug.

So a sliding window has to do two things on every call it intercepts:

- Read the bag's six slots back into the store before deciding anything, so the
  two cannot drift apart.
- Move the window, if nothing visible is free but the store has room, until a
  free slot is visible, rewrite the bag, and only then answer with an index
  between 0 and 5.

The game never receives an index it cannot write to.

---

## Inventory cursor and scrolling

The inventory cursor is a single index from 0 to 5, held at `+0x2BC` in the
menu object. The panel is two columns wide, so a vertical move is a step of
two.

Four movement paths, all reading and writing that one field:

```asm
; up, at 0x005E3BD1
mov  eax, [edi+0x2BC]
cmp  eax, 2
jl   0x005E510E            ; already on the top row: refuse
add  eax, -2
mov  [edi+0x2BC], eax

; down, at 0x005E3C99
mov  eax, [edi+0x2BC]
add  eax, 2
cmp  eax, 6
jge  0x005E510E            ; would leave the panel: refuse
cmp  byte ptr [edi+0x2C6], 1
mov  [edi+0x2BC], eax

; left, at 0x005E3D5B
mov  eax, [edi+0x2BC]
mov  ecx, 5
cmovs eax, ecx             ; ran off the start: wrap to the end

; right, at 0x005E3E6D
cmp  eax, 6
cmovge eax, ecx            ; ran off the end: wrap to the start
```

Horizontal movement wraps within the six visible slots, which is already the
behaviour a scrolling panel wants. Only the vertical moves refuse at the edge,
and those are the two places where a window can scroll instead.

That is the partner's half. The played one has the same paths over `+0x2B4`,
and the second item of a Combine over `+0x2B8`.

### The press the game refuses

The refusal of a down-move is one conditional jump, `0F 8D` and a distance,
to the end of the list's routine at `0x005E510E`:

| Selection | The jump |
|---|---|
| the list, phase 2 (`+0x2B4`) | `0x005E20E2` |
| second item, phase 0xB (`+0x2B8`) | `0x005E4CD5` |
| other half, phase 7 (`+0x2BC`) | `0x005E3CA5` |

Each leads to the mod first and then on to the same place. By then the game
has settled everything else: no message is up, nothing was confirmed, and the
selection was on the bottom row before the press. Up is left alone, because on
the top row it goes to the tabs above the panel.

What was pressed stays in two registers through the whole routine. `esi`, from
`0x005EF420`, has what went down in this frame; `ebx`, from `0x005EF340`, has
that and what is repeating, which a key held does after thirty frames. The
game steps by `ebx` and the mod scrolls by `esi`, so a key held stops at the
last row in view.

| | Keys (a bit per virtual key, `[0xE2E148]`) | Answer |
|---|---|---|
| Up | the arrow, W, numpad 8 | `0x10`, stick `0x10000` |
| Down | the arrow, S, numpad 2 | `0x40`, stick `0x40000` |
| Left | the arrow, A, numpad 4 | `0x80`, stick `0x80000` |
| Right | the arrow, D, numpad 6 | `0x20`, stick `0x20000` |
| Confirm | Enter, F | the mask at `[0xE2D7C8]+0xB6C` |
| Cancel | Escape | the mask at `[0xE2D7C8]+0xB70` |

The bits of the keyboard are at `+0x160` for what went down and at `+0x1C0`
with repeats; those of the pads at `[0xE2D7C8]+0x1A0` and `+0x1AC`, `0x2CC`
apart, by the number at `+0xC38`.

The mod's thread used to look at the keyboard and the pad on its own, every
forty milliseconds: of 24 taps of one frame, 14 fell between two looks.

Down on the last row there is goes back to the first. The two bags scroll
together, and each is opened on its weapon, so they can be pages apart; what
counts is the end of the one being gone through. Through v1.5.1 both had to be at
theirs, and with one on its last page and the other on its first the next three
presses moved nothing that could be seen.

---

## The menu object

Observed by patching the cursor read and reporting what the game passed.

| Offset | Meaning |
|---|---|
| `+0x2BC` | cursor position, `i32` |
| `+0x2C6` | byte compared against 1 on the downward path |

The cursor is a single index over the six slots. Vertical movement steps by two
because the panel is two columns wide; horizontal movement steps by one, so odd
values occur — 5 was observed at the bottom right.

### The menu does not appear to hold a bag pointer

A probe searched `0x600` bytes of the menu object for any value equal to a known
bag address, or to the parent object holding one at `+0x20` or `+0x60`, then
followed each plausible pointer one level and searched again. It found no path.

That is a soft negative — the search stopped after 64 followed pointers — but it
points at a likelier explanation: the panel stores which *character* it is
showing and resolves the bag through the accessor each time it needs it. Under
that reading, the field to look for holds one of the ids the accessor
recognises: 1, 2, 3, 5 or 7.

Resolving this matters because a scroll hook has to know which store to move.
Scrolling the wrong character's store would show the player the other
character's inventory shifting on its own.

---

## How the game reaches a bag

Nothing in the game holds a bag pointer for long. It asks for one whenever it
needs one, through a small family of accessors, and uses the answer immediately.
That is what makes a larger inventory possible at all: replace the accessors and
the game works on storage this mod owns, without a single byte of its own layout
changing.

| Address | Signature | How it picks the character |
|---|---|---|
| `0x004DC8B0` | `Bag* __thiscall(owner, id)` | given as an argument |
| `0x004DC8E0` | `Bag* __thiscall(owner)` | the played character |
| `0x004DCA00` | `Bag* __thiscall(owner)` | the partner |
| `0x0050DC70` | `Bag* __thiscall(owner, id)` | wrapper; unwraps a `tsl::optional` and calls `0x004DC8B0` |

All four end the same way, and this is the whole of their logic:

```asm
cmp  eax, 1 / 2 / 3   ->  lea eax, [owner+0x20]
cmp  eax, 5 / 7       ->  lea eax, [owner+0x60]
otherwise             ->  xor eax, eax
```

`0x004DC8B0` is the one that matters most: thirty call sites reach it directly,
and `0x0050DC70` funnels dozens more into it. A mod that hooks only the two
argument-less accessors leaves all of those seeing the game's own bag — which is
exactly what happened here, and why items handed out at the start of a game
bypassed this mod entirely.

The two that take no argument ask the game who the character is:

| Address | Returns |
|---|---|
| `0x00DCBF3C` | global holding the object that knows the characters |
| `0x004EC780` | `__thiscall(holder)` - the played character |
| `0x0096CD30` | `__thiscall(holder)` - the partner |
| `0x00522AF0` | `__thiscall(character)` - that character's id |

All four are `__thiscall` taking nothing but `this`, and all four end in a plain
`ret`, which matters to anything calling them from outside.

---

## How the panel is drawn

```asm
0x005E7240  draw_panels(menu)
              call 0x004DC8E0        ; the played character's bag
              push edi               ; and hand it straight on
              call 0x005E6D40        ; draw one panel
              ...                    ; then the same for the partner

0x005E6D40  draw_panel(menu, bag, ...)
              mov  ecx, [esp+8]      ; the bag
              test ecx, ecx
              je   done              ; a null bag draws nothing at all
              ...
              call 0x004DC290        ; Bag::item_at, per slot

0x004DC290  Bag::item_at(index)
              cmp  esi, 6            ; bounds check
              lea  eax, [esi*8+4]    ; items[index]
```

Two consequences.

A null bag makes the panel draw nothing, which means the partner panel is a
generic surface rather than something tied to a partner existing.

And the panel is built when the inventory opens, not redrawn every frame. The
item *description* under the panel does come off the bag live and updates on its
own; the item *icons* do not. Changing what a bag holds while the inventory is
open therefore shows in the text and not in the pictures until it is closed and
reopened, unless the drawing is asked to run again.

That is worse than it looks, because an action goes to what the bag holds and
the player goes by the picture. Seen in the game with v1.5.0's rules: choose
Combine, scroll to look for the second item, and go back. The mod let go of the
row it had been holding, the window returned to where it was, nobody asked for a
redraw, and with the cursor on the picture of the hookshot the text said
"Handgun" and so did every action. The mod now notes which slots each panel had
at the last draw, compares them each time a bag is asked for with the list on
screen (`+0x290` is 0, phase 2 or later), and draws again if they differ. The
game itself runs `0x005E7240` from any of those phases.

### Related

`0x004DC820` is the game's own "how many slots does this item take" function,
with a jump table at `0x004DC864`. It is a better source for that than any
hand-copied list of two-slot item ids.

---

## The menu object

| Offset | Meaning | How it was established |
|---|---|---|
| `+0x294` | state counter | `inc [edi+0x294]` at `0x005E1EF6` and `0x005E1EC4` |
| `+0x2BC` | cursor, 0 to 5 | read and written by every cursor path |
| `+0x2C6` | byte compared against 1 | on the downward cursor path |
| `+0x2CA` | written 0 and 1 near the character switch | candidate for which panel is active |

The cursor is one index over the six slots. Vertical movement steps by two
because the panel is two columns wide; horizontal steps by one, so odd values
occur.

Pressing up on the top row already moves to the tabs above the panel. That gesture
is taken, and a mod that claims it breaks something the player uses.

---

## Save file layout

Parsed on 2026-11-28 from a real `data0.bin`: decrypted, re-encrypted to the
identical bytes, and checked against inventories whose contents were known.
An earlier version of this section described the save manager's in-memory
buffer (`0xC8` header, slots, tail) as if it were the file; the sizes added up
and the reading was wrong.

### Encryption and checksum

The whole 2337008-byte file is Blowfish in ECB mode. Blocks are eight bytes,
with each half read as a little-endian word. The tables are the standard ones
and sit unencrypted in `.rdata`. The key is a 32-character string the game
passes to its save manager at `0x006132ED` (`push 0x00CE7938; call
0x008B3CF0`); writing goes through `0x008B3660`, which wraps the file stream in
a cipher stream (`0x006F9FC0`). The key is not reproduced in this repository;
`tools/savelab` reads it from the player's own executable.

Because the mode is ECB, an empty stretch of the file encrypts to one repeating
eight-byte block, which is how the cipher was recognised.

Decrypted:

| Offset | Size | Field |
|---|---|---|
| `+0x00` | 4 | `1` |
| `+0x04` | 4 | `1` |
| `+0x08` | 4 | bytes in the offset table, `0x58` |
| `+0x0C` | 20 | SHA-1 of everything from `+0x40`, stored as five little-endian words |
| `+0x20` | 4 | bytes from `+0x40` to the end |
| `+0x40` | 88 | 22 offsets from the start of the file, one per object |

The SHA-1 routine is `0x006F9850`; its initial state is kept XORed with
`0xBEEFF00D` in `.data`, which hides the familiar constants from a search.

### Objects

Each object is `u32 name hash, u32 0xC, u32 size, u32 0` followed by `size`
bytes. They are sorted by hash, so the slots are not stored in order. The
names, registered at `0x00613640`, are `VERSION` (4 bytes), `SYSTEMDATA`
(`0xA8` bytes) and `GAMEDATA%d` for each of the twenty slots (`0x1C850` bytes).
The hash is the CRC-32 of the name.

In memory the save manager holds the same slots twice: a working copy at
`this+0xC8 + slot*0x1C850` and the file image at `this+0x23A7C8 +
slot*0x1C850`. Saving fills the working copy and copies it across; loading
copies the other way and then hands each part to its owner.

### Inside a slot

From the routine that writes a slot (`0x006136D0`) and the one that reads it
(`0x006127D0`). Offsets are from the start of the slot's data.

| Offset | Written by / read by | What |
|---|---|---|
| `+0x04` | inline | byte from `[0xDCC018]+0x28` |
| `+0x05` | inline | byte from `[0xDCBE9C]+0x38` |
| `+0x06` | inline | 0 when the played character's id is not 5 or 7; otherwise 1 or 2 |
| `+0x07` | inline | byte from `[0xDCBE9C]+0x34` |
| `+0x08` | inline | whether the byte at `[0xDCBE9C]+0x60` is non-zero |
| `+0x09` | inline | byte from `[0xDCC06C]+0x40` |
| `+0x0C` | `0x0059D4A0` / `0x0059D400` | state object `[0xDCBE9C]`: `+0x2C..+0x4F`, `+0x64`, `+0x68` |
| `+0x38` | `0x0059BA30` / `0x0059B9A0` | the story flags, `0x11C` bytes from `[0xDCC014]+0x20` |
| `+0x154` | `0x004115D0` / `0x004103E0` | the table of objects at `[0xDCC010]`; see "What the world remembers" |
| `+0x1C78C` | `0x004DDDD0` / `0x004DDCE0` | the inventory, `[0xDCBF44]` |
| `+0x1C808` | `0x004ECBB0` / `0x004ECA20` | the character holder, `[0xDCBF3C]`, 28 bytes |
| `+0x1C824` | `0x00404340` / `0x00403430` | manager at `[0xDCBF38]` |

The bytes at `+0x04..+0x09` are a summary of the fuller state that follows;
what each means beyond its source is not established.

The inventory part is the two bags back to back: six items of `(i32 id, i32
count)`, the personal item, the equipped index. That is 60 bytes each, where
the bag in memory is 64 — the field in front of the array is not stored.

Loading writes the bags straight into the inventory object (`0x004DDCE0`),
without going through a bag accessor. This mod sees that as its mirror of the
game's bag no longer matching. `0x006127D0` has two callers: `0x00612F83`, the
sweep over all twenty slots when the game reads its save file, and
`0x00612FC5`, the slot the player chose. The slot is already in memory when it
starts, in the file image, so a record beside it can be compared with the six
before they are copied anywhere.

Saving copies the same two bags out of the inventory object (`0x004DDDD0`,
called at `0x006138D6`), again without an accessor. What the game wrote into a
bag after it was handed one is in the save only if somebody copies it there: a
shot takes a round out (`0x004DB9C0`), a reload and a Combine tidy the six up.
Up to v1.5.0 the mod brought the game's own bags up to date on accessor calls
alone, and with one character alone there may be none between the last shot and
a save made on the spot. The save then held one version of the six and the
side file another, the two did not match on load, and everything outside the
window was dropped, the box with it. The six now go into the game's own bags
as the save routine starts.

The ribbon a save costs is not in that save. It is written with the ribbon
still in the bag, and the session that goes on takes it afterwards
(`0x0060BAF9` finds it, `0x0060BB30` removes it). A session that begins by
loading such a save takes it right after the load, before the player sees the
room: `0x0060F1B2` asks for the bag, `0x0060F1B9` searches it, `0x0060F1F6`
asks again and `0x0060F1FD` removes one. The only thing asked first is whether
the count of saves in it (`[0xDCBE9C]+0x38`, `0x0060F144`) is above zero, so it
happens on every load, and nothing in the save says who asked for the screen.

A save made with this mod's key is written with one ribbon more than the
player has, and that is the one both of these take. It is put in the pile just
before the screen is asked for, and taken back on the first frame of phase 1 if
the game took none, which is a screen closed without saving. The pile can go
one over its limit in between. The limit is only looked at when something is
picked up (`0x004DBC70`), and nothing can be until the ribbon has been taken.
With `SaveNeedsRibbon=1` nothing is added, and the one they take is the player's.

The character holder's 28 bytes do not say whether a partner is in the party:
`0x004ECA20` restores five plain fields and one character's two values. Where
that is recorded has not been found.

## Save and load patch sites

Verified in the runtime dump on 2026-08-25, and identical to the sites the
re0box reference table lists for this build.

| Address | Instruction | Meaning |
|---|---|---|
| `0x006136D9` | `imul edi, 0x1C850` | saving: `edi` holds the slot index |
| `0x006127E1` | `imul esi, 0x1C850` | loading: `esi` holds the slot index |
| `0x0041240C` | `call 0x004112B0` | first call of the new-game routine |

Confirmation: a pattern search for `69 ?? 50 C8 01 00` (`imul reg, 0x1C850`)
finds fifteen sites in eight functions; these two are the ones inside the
functions at `0x006136D0` (save) and `0x006127D0` (load), each reached with the
slot still un-multiplied in its register. Twenty slots at that stride are
2336320 of the file's 2337008 bytes; the rest is the header, the offset table,
the object headers and the two small objects described under "Save file
layout".

Both `imul` sites are six bytes and are replaced by a five-byte jump plus one
`nop`; the trampolines re-execute the `imul`, which also recreates its flag
state. The new-game site is a five-byte call replaced by an equal-length call;
the original target is read from the instruction, and is only trusted when it
lies inside the game's code section.

The mod's own data goes to `re0inv_saves.bin` beside the executable — the
game's `data0.bin` is never written.

## Opening the save screen

Read on 2026-11-28 for the save-anywhere feature.

The room manager lives at the global `0x00DCBEB4` (the accessor at
`0x00402500` reads it). Its phases are a small stack at `+0xB8`:

| Offset | Field |
|---|---|
| `+0x14` | the current phase |
| `+0x18` | the phase asked for, or `-1` |
| `+0x1C..` | the phases to go back to |
| `+0x3C` | how many of those there are |

`set_room_phase` (`0x00610E00`) is `add ecx, 0xB8; jmp 0x0060A340`, and all
that does is push the current or pending phase onto the stack and record the
new one as pending. `0x0060D780` is the matching getter: `add ecx, 0xB8; jmp
0x008EDBB0`, which returns `+0x14`.

The table at `0xDAEEE0` has one object for each phase, and the game's own class
names say what they are:

| Phase | Class | | Phase | Class | |
|---|---|---|---|---|---|
| 0 | Init | | 12 | Movie | |
| 1 | Main | the game in play | 13 | Event | |
| 2, 3 | Message, MessageImm | | 14 | Dead | "You Are Dead" |
| 4 | DoorLoad | | 15 | Opening | |
| 5 | SubScreen | the inventory | 16 | StaffRoll | |
| 6 | Save | | 17 | Ranking | |
| 7 | UpCut | a close-up | 18, 19 | WeskerTitle, WeskerRanking | |
| 8 | Option | | 20, 21 | OmakeTitle, OmakeResult | Leech Hunter |
| 9 | Change | switching characters | 22 | PlayDemo | |
| 10 | EventDemo | a scene | 23 | Exit | |
| 11 | Map | | | | |

The message routine at `0x0054F620` is the game's own test of whether the
player may be interrupted. After `cmp eax, 1` on the current phase it
consults five more objects, each skipped when its global is null, and gives
up if any says busy:

| Global | Busy when | Through |
|---|---|---|
| `0xDCBEB0` | `[[obj+0x24]+0x14] != 8` | `0x005FC6F0`, `0x005FB230` |
| `0xDCBEB8` | `[obj+0x44]` is not 5, unless it and `[obj+0x48]` are both `-1` | `0x00551CA0` |
| `0xDCBEA0` | the byte at `[[obj+0x20]+0x280]` is set | `0x005A7670` |
| `0xDCBEBC` | the byte at `[obj+0x678]` is set | inline |
| `0xDCBEA4` | bit 10 of `[[obj+0x20]+0xC]` is set | inline |

None of the five has been named. Whether every scripted sequence trips one
of them is not established.

The phases are run once a frame by `0x0060A230`, called with `ecx` on the
stack at `+0xB8`. It applies the phase asked for, if any (`cmp eax, -1` at
`0x0060A236`, then `0x0060A410`, and `-1` back into `+0x18`), and then calls
the current phase's object through its vtable at `+0x1C`. The table of phase
objects is handed over at setup, `0x0060D7C1` pushing `0x18` entries at
`0xDAEEE0`. Its only direct reference is the tail jump at `0x00610C4D`, the
end of the room manager's own per-frame routine at `0x00610BB0`, which skips
it while the game is paused (`[0xE2D904]+0x60` and `+0x64`). It starts
`push esi; mov esi, ecx; mov eax, [esi+0x18]`, six bytes with nothing
relative in them.

That routine runs whatever the party. The bag accessors do not: while a
partner is in the party something asks for their bag every frame, but with
Rebecca alone on the train nothing asks for any bag while she walks. Save
anywhere first waited for an accessor call and so did nothing until Billy
joined (a player's log: three key presses, no answer to any).

Two places ask for phase 6, and both do the same thing first:

```asm
; the typewriter, after "yes"          ; the save offered at the end of the game
0x0057AE0C  call 0x00405120            0x0057F4F4  mov eax, [0xDCC018]
0x0057AE1B  mov  [eax+0x28], bl        0x0057F519  mov byte ptr [eax+0x28], 0xC
0x0057AE22  push 6                     0x0057F542  push 6
0x0057AE36  call 0x00610E00            0x0057F544  call 0x00610E00
```

The byte at `[0xDCC018]+0x28` is the one the slot writer copies to `+4` of
the slot. The typewriter's value comes from its script (`0x0057CCC0` reads it
at the top of the routine); the saves at hand carry 1 for one made on the
train and 4 for one made in the training facility. Apart from the slot
writer, every reader of the live byte only compares it with `0x0C`. No code
writes it back on load: the only register write to it in the whole image is
the typewriter's.

Phase 6 outlives what is seen of it. Watched on 2026-12-28 by reading the
phase through a save: the list is gone about seven seconds after the key, and
the phase stays 6 for another ten before 1 comes back. The inventory does not
open until then. It is the same after a typewriter, and with nothing saved.

Phase 6 ends with 1 for a screen that was left (the count of saves, raised on
the way in, is put back) or 2 for a save that was made. After a save it takes one
ink ribbon from the played character's bag, if there is one (`0x0060BAD2` to
`0x0060BB30`), whoever asked for the screen. Leech Hunter is let off that. It
does so before it leaves the phase, so by the first frame of phase 1 the bag is
as the save left it.

### When the typewriter says no

`save_point` (`0x0057A9D0`) does not ask its question, and answers with message
`0x1C`, while any of these is so:

- one of the two countdowns of the script manager, `[0xDCBEBC]+0x2C` and
  `+0x30`, is not -1.0;
- bit 12 of the state word is set (see "Holding the player still");
- a living enemy shares the room of the played character (`0x004ECAB0`) or of
  the partner (`0x004ED8A0`).

The first countdown is `TimeAttack` (`0x0056AB70`), in thirtieths of a second,
and `TimeAttackEnd` (`0x0056AC60`). The story has three stretches of it: the
brakes of the train (`TimeAttack 6300 0`, in `tr00`), the rescue in the training
facility (`TimeAttack 9000 1`, in every one of its rooms until `dm05` ends it) and
the last fight (`TimeAttack 9000 0`, in `pl18`). None of this is in
a slot of the save: a save made in the middle comes back with no countdown.

Save anywhere asked for less than the typewriter until v1.5.1, and saved in the
middle of all three. It also saved between the last bite and the death screen,
which is about 0.7 s of phase 1 with a life of 0: the save that makes opens on a
dead character. It now asks what the typewriter asks except for the enemies,
which are left out on purpose, and in the story only.

### When the inventory button counts

Phase 1 (`0x00608B40` to `0x00609440`) goes through all of this before the
button is heard, and it is the shortest list there is of when the player is
free to do something:

- bits `0x2303` of the state word are clear: 1 and 8 at `0x00608F35`, 9 at
  `0x00608F6D`, 0 at `0x00608F93`, 13 at `0x00608FB9`;
- what is being played is not 2;
- `[[0xDCF344]+0x70]+0x48` is not 2 (`0x00625C80`);
- `0x005D7550` agrees, which asks `0x004EC1E0([0xDCBF3C], 4)`.

`0x004EC1E0` answers eleven kinds of question about the played character (table
`0x4EC614`): 0 is switching characters, 4 the inventory, 5 the map, 10 leaving
an item (`0x005E7BAF`). For 4, 5 and 6 (`0x004EC372`) it is free when the word at
`[character+0x67B8]+8` is 0 and the one at `+0xC` is not from 7 to 13. Those are
what the character is doing; which number is which was not looked up.

### Save rooms and their labels

The label is an index into `message_savepoint`, which has thirteen names:
1 Cabin, 2 Hall, 3 Conference Room, 4 Observation Room, 5 Church, 6 Machine
Room, 7 Library, 8 Panel Room, 9 Control Room, 10 Lodgings, 11 Storage,
12 Clear (the end-of-game save) and 13 Basement 2F. There is no name for a
room without a typewriter.

The typewriter is script command 81, `save_point`, with one byte of argument
(the command table at `0x00CD57D8` has twelve-byte entries of handler, format
and name; `0x0057A9D0` is the handler of entry 81, format `U1`). The script
reader takes each command as a big-endian word, so in a room's script
(`event\<room>` inside `arc\scene\<room>.arc`) a typewriter is the bytes
`00 51 <label>`. Searching every room's script for that gives:

| Label | Rooms |
|---|---|
| 1 Cabin | `tr04`, `tr1c` |
| 2 Hall | `sh00`, `sh0a`, `sh29` |
| 3 Conference Room | `sh0b`, `sh22`, `sh23`, `sh24` |
| 4 Observation Room | `dm03` |
| 5 Church | `ch0f` |
| 6 Machine Room | `ch05`, `ch17`, `ch18`, `ch19` |
| 7 Library | `ch0d` |
| 8 Panel Room | `bt04` |
| 9 Control Room | `pl01`, `pl1a` |
| 10 Lodgings | `pl07` |
| 11 Storage | `pl20` |
| 13 Basement 2F | `dm05` |

Rooms listed together have byte-identical scripts: the same room in another
version. Three more matches (`tr09`, `dm04`, `pl0c`) sit in the middle of
other data and were left out.

Room numbers run through the stages end to end. `0x0061A520` turns a number
into a stage and the table at `0x00DB0B70` gives each stage's first room:
`tr` 0, `sh` 36, `dm` 86, `ch` 99, `bt` 132, `pl` 141, then the cutscene
stages from 175. The room being played is `[[room manager+0x20]+0xC]`
(`0x0060D4F4`, `0x0060DC25`).

Two saves confirm the numbering and the table: one made at the Cabin
typewriter holds room 4 for the played character and label 1; one made in the
Observation Room holds room 89 and label 4. A slot keeps each character's
room as the two words 20 bytes before the first bag.

## What the world remembers

Read on 2026-12-28, to tell an item that was used from one that was lost. All
of it is in the save.

### Objects

`[0xDCC010]+0x28` is a table of `0x4E8` entries of `0x5C` bytes: everything
that stands in a room and has to be found the same way later.

| Offset | |
|---|---|
| `+0x04` | the room, `-1` for an entry not in use |
| `+0x0C` | what it is: `0x71` an item lying there, `0x78` one a script hands over, 0 an item that was picked up |
| `+0x10` | the item's id |
| `+0x14` | a 16-bit event: if not zero, the item is only there once flag 786 + this is set (`0x0057DA5E`, `0x0057DA66`) |
| `+0x20` | how many there were at first |
| `+0x41` | 1 once an item handed over by a script was taken |
| `+0x44` | how many there are now: part of a pile can be taken and the rest left lying |

A new game fills it from one of the game's placement tables, by difficulty.
`+0x24FAC` of the manager is how many entries that made, `-1` before the first
game of the session; an item the player puts down gets an entry after those.

Taking an item writes 0 to the kind of an entry the game started with
(`0x004DE730`; the comparison with the count is `cmp esi, eax`, the write
`mov [eax+4], 0` at `0x004DE816`) and gives back an entry made for a dropped
one (`0x00412060`). A script's item gets its byte set at `0x005E6B2C` and
`0x005E6B60`. Nothing else writes either, so the first entries are a record of
every item ever picked up.

The characters are in the same table. For them `+0x0C` is the character (2 for
Rebecca) and `+0x10` the kind of weapon the model holds: 0 none, 1 the knife, 3 a
handgun, 5 the shotgun, 7 the grenade launcher (Rebecca's entry is at `+0x10C8` of
a slot; read in 40 saves). The bag says separately what is in hand, and making the
character equips that (`0x00512C77`). The two always agree in play, because closing
the inventory is what changes the model. Write a weapon into the bag from outside,
save, and loading that save closes the game at `0x005120B2`, before anybody asks
for the bag again: the knife in the bag with a 3 here did, with a 1 it loaded.

Two things to know when reading it. Some items have both a lying entry and a
script's in the same room, and taking one marks only the one that was in
sight. And there is a second Dial (118) in room 134 that nobody can pick up:
the scene the player walks into there deletes it.

### Flags

`[0xDCC014]+0x20`, one bit each: flag n is bit `n % 8` of byte `n / 8`
(`0x0059B8D0` reads one, `0x0059BD50` sets one). The scripts write them as
`fG.I`, which is `G * 256 + I`; `SetEnemyFlag f0.N` is flag 786 + N. What was
sent up in a dumbwaiter is kept here too, as sixteen flags read as a number:
the item's id, from flag 288 on the train and from 432 in the laboratory.

A key is only offered for discarding once every door on its own list is open:
`key_check` (`0x00579610`) answers 0 when every flag of that list is on. The
lists hang from `0xD97A10`, eight bytes a key: its id as a word, then a pointer
to the flags, words up to `0xFFFF`. That is also how the table itself ends.

| Key | Flags |
|---|---|
| 64 | f0.4 |
| 65 | f0.1 |
| 67 | f0.43 |
| 68, 108 | f0.27, f0.37 |
| 70, 110 | f0.35 |
| 103 | f0.2 |
| 114 | f0.0, f1.18, f1.20 |

### What is being played

`[0xDCBE9C]+0x5C`: 0 the story, 1 Leech Hunter, 2 the other. `+0x34` beside it
is the difficulty, which is easy to take for it. `0x00A885B0` answers `ecx +
0x50` and its callers compare `[eax+0xC]` with 1; the way to the title screen
puts it back to 0 (`0x0040534C`). With 2 the bags are emptied and neither the
inventory nor the map opens; it is most likely the demonstration the title screen
falls into. None of it is in the save.

The placement tables go by difficulty, 0 to 2, and Leech Hunter has the fourth
to itself (`0x0060B2FD`). No other number is ever used: the four places that
write the difficulty write 0, 1 or 2 (`0x005EC9E8`, `0x005ECA1B`, `0x005ECA4E`,
`0x005ED96F`).

The game is made of parts that replace one another whole: the object at
`[0xE2D8C0]` jumps to one through `+0x28` of its vtable. The start screen is
`0xDCC110`, the title `0xDCC140`, the game `0xDCBFE4`, Leech Hunter's own start
and title `0xDCC024` and `0xDCC04C`. The title's menu (`0x005ECA90`) writes at
`[0xDCBE9C]+0x74` which new game it is, 1 or 2, and jumps to the game; or jumps
to Leech Hunter's start, which writes 3 on its way. Both 1 and 2 are the story to
`+0x5C`, and both begin with Rebecca alone in room 7.

A room can have a later version with a number of its own: 18 to 35 are the train
over again, 77 is the hall (36) as Leech Hunter starts in it, 72 is 47. The room
object holds both, its own number at `+0xC` and the first version's at `+8`, and
everything that lies in a room, and its script, goes by `+8`.

Which one is loaded is up to `0x0061FE90(room)`. The object `0x0059FA50([0xDCFFFC])`
hands out keeps, for 38 of the rooms, a list of flags and of the room each one
stands for, and the first flag that is set decides: for the hall, f0.144 for 77
and then f0.26 for 46. With none of them set it is the room itself. A scene
belongs to the version it was written for. Run in a later one it can put someone
at a place that is not there, and the game closes when it looks for a camera
(`0x00618C99`).

A new story always starts with the same two bags (`0x004DDA30`): Rebecca's
handgun with 15, 30 rounds and item 123; Billy's with 15, a knife, 15 rounds
and the lighter, item 105. `0x004DD880` then adds what a finished game
unlocked, and nothing else.

### The wreck of the train

The train is rooms 0 to `0x11`. When it is wrecked, `0x0057D8B0` goes over
those (`cmp edi, 0x11` at `0x0057DB6A`), keeps the ten best things left lying
in them, by a list of ids at `0xCD76C8` that begins with the hookshot, and
frees the rest.

### Holding the player still

Scripts stop the player with two bits at `[0xDCBE9C]+0x50`, which none of the
tests under "Opening the save screen" looks at. Bit 0 is `anim_stop`
(`0x0057A34D`) and `CharPause` (`0x0056C7E2`), cleared at `0x0057A3FD` and
`0x0056C862`. Bit 1 is `PlayerPause` (`0x0056C64D`), `EventPhaseIn`
(`0x0056CC82`) and `Demo_Start` (`0x00571C9A`), cleared by `PlayerContinue`
(`0x0056C72D`). A script that takes an item away and plays the scene of its
use holds the player for all of it.

The same word has three more that stop the inventory button: 13 is
`ControlPause` (`0x00574A32`, cleared at `0x00574AB2`), 8 and 9 are two timers of
the room manager (`0x00608C41`, `0x00608D0C`; `0x00610FC0` starts one). Bit 14
goes with `CharPause` and `EventPhaseIn` and stops nothing by itself. Bit 12 only
keeps the typewriter shut, and nothing was found that sets it.

### Life, and losing it

A character's life is the word at `+0x1030`: `0x00522DF0` reads it,
`0x00529310` writes it (`__thiscall`, `ret 4`). The played character is
`0x004EC780([0xDCBF3C])`. `0x0050FB30` takes off what a blow costs and never
leaves less than 1 (`cmp edi, 1; cmovge`), so what kills is somebody else's
write; a character whose life is written to 0 from outside goes on walking.

Dying was watched on 2026-12-28 with one point left and a zombie: life 0, the
room in phase `0xE` a second later ("You Are Dead"), phase `0x17` after nine
more, and then no room at all and the title screen. Loading from there is the
same path as after "Quit Game", and neither goes through the inventory's own
way out.

`0x004ECAB0([0xDCBF3C])` answers 1 when no living enemy (`0x004EBB90`, ids
`0x10` to `0x6F`) shares the played character's room. The typewriter asks it
at `0x0057ABBE` and answers with message `0x1C` instead of the save screen if
there is one. Save anywhere does not ask.

### Changing rooms

`0x00552AE0([0xDCBEB8], room, entry, model, sound)` is what the scripts'
`door` runs. It takes one door at a time: asked for a second one while the
first is still at work, it runs into an assert (`0x00552D13` in the stack) and
the game closes.

## Partner-half navigation (inventory phase 7)

The inventory state machine at `0x005E1D10` dispatches on `menu+0x294`. Phase 7
is "the selection is in the partner's half", entered at `0x005E3A48`:

```asm
0x005E3A48  mov al, [edi+0x28B]      ; exchange field; 0 allows
0x005E3A4E  test al, al
0x005E3A50  jne 0x005E3A94           ; 1/2/3 -> refusal messages 0x2E/0x2F/0x30
0x005E3A52  cmp [edi+0x2CA], al      ; partner half shown yet?
0x005E3A5E  mov byte [edi+0x2CA], 1  ; show it now if not
0x005E3A74  mov dword [edi+0x2BC], 0 ; partner-half cursor to slot 0
0x005E3A85  mov dword [edi+0x294], 7 ; enter phase 7
```

The phase-7 handler re-validates every frame before reading input:

```asm
0x005E3B9E  cmp byte ptr [eax+0x25], 1   ; partner no longer exchangeable?
0x005E3BA2  je  0x005E50F7               ; kick back to phase 6
0x005E3BA8  mov eax, [0xE2D7C8]          ; then the input tests
```

That byte tracks the partner walking out of exchange range. With the item box
in the partner half this fired whenever the real partner wandered, which threw
the selection out of the box on the next frame — the box worked exactly when
the partner happened to stand close. The mod detours the pair at `0x005E3B9E`
(ten bytes, unique in the binary) and passes the validation while the box is
open; without the box the original compare is reproduced.

Navigation inside the half operates on `menu+0x2BC` (up at `0x005E3BD1`, down
around `0x005E3C99`, left at `0x005E3D55`, right around `0x005E3Exx`), which is
also where the earlier finding "menu+0x2B4 is the played half's cursor,
menu+0x2BC the partner's" comes from.

## Adding an item: `Bag::add_item` at `0x004DB4C0`

Picking an item up ends in `Bag::add_item(this, id, count)`. What it does
depends on the item's width, from `0x004DC820`:

- Width 2 (`cmp eax, 2` at `0x004DB557`): `count_empty` (`0x004DB55C`) must
  return at least 2, then `first_empty` (`0x004DB568`) names the slot,
  `0x004DC240` writes the item there and `organize` (`0x004DA9D0`, called at
  `0x004DB583`) lays the pair out.
- Otherwise the slot-finding helper `0x004DAFB0` is used (`0x004DB5BE`,
  `0x004DB5F3`). It has the same width branch at `0x004DB081`, with
  `count_empty` at `0x004DB086` and `first_empty` at `0x004DB092`.

`organize` asserts every slot index it computes against six (`cmp esi, 6; jb`
at `0x004DADC1`, and the same test at `0x004DADA8`, `0x004DADE5`, ...). Failing
it calls the fatal error routine at `0x00401F50`, which formats a message and
then writes to address zero on purpose: the process dies with `0xC0000005` at
`0x00401F78`, `re0hd.exe+0x1F78`. Every "crash" with that offset is one of
these assertions, not a memory fault.

### Joining an existing pile

For a single-slot item the helper asks one more question before it looks for
an empty slot:

```asm
0x004DB09F  push dword ptr [esp+0x18]   ; amount
0x004DB0A3  push esi                    ; item id
0x004DB0A4  call 0x004DBC70
0x004DB0A9  test al, al
0x004DB0AB  je   short 0x004DB0BA       ; no room: go on to first_empty
0x004DB0AD  ... mov eax, 0xA            ; room: answer "merge"
```

`0x004DBC70(bag, id, amount)` adds up, over the six slots, the room left in
every pile of that item — the limit comes from `0x004DC880`, and `0x004DD470`
answers `-1` for items that do not pile at all — and says yes when the amount
fits. On `0xA`, `add_item` calls `0x004DC070` (`0x004DB5CE`), which walks the
same six slots and pours the amount in.

Where it pours is not only the piles. The room in a slot comes from a table at
`0x00CC69E0`, `[kind of the new item * 15 + kind of what is in the slot]`
(`0x004DC152`), and it has two entries for each item: its own pile and *an
empty slot* (kind 0 of `0x004DD3D0`), both with the item's limit. No other pair
has any, so nothing is poured into a different item. The first slot in order
with an entry takes what fits (`0x004DC178`), and one that was empty gets the
id written in (`0x004DC1A4`, `0x004DC209`).

In the game's own bag that never matters, because `0x004DA9D0` packs the six
after every change and an empty slot cannot come before a pile. In a page of
the store it can: something on it was used or put down while another page was
in view. Seen with rounds in slot 9 and slots 7 and 8 empty: the check found
the pile, and the merge started a second one in slot 7. So a yes from the hook
on `0x004DBC70` also moves the piles in view ahead of the empty slots in view.

Neither looks past the six slots of the bag it was handed. Through the window
that means a pile on another page is not found and the pickup starts a new
one. `0x004DBC70` has one caller, the helper; the helper is reached from
`add_item` and from the pickup screen's state machine (`0x005E12BD`, a single
state change that leads to its own `add_item` at `0x005E1432`). Neither holds
a slot number across the call, so the hook on `0x004DBC70` may move the
window to the pile, exactly as `first_empty` may move it for this helper.

Its prologue is `sub esp, 8; push ebp; push edi` — five bytes, three whole
instructions — and its two callees call nothing, which matters because the
sweep holds the registry's lock while the original runs.

### The promise the hooks must keep

Both hooked methods answer for a store larger than six, but the game acts on
the answers inside the six-slot bag it holds. So `count_empty` reports the
most empty slots any single window position can show, never the store total,
and a two-slot `first_empty` moves the window to that position before
answering.

Confirmed the hard way: told 3 with one empty slot in view, `add_item` placed a
two-slot item in slot 5, `organize` reached for slot 6 and the assertion above
ended the game. The dump (`re0hd.exe.33708.dmp`) had `esi = 6` and the return
address `0x004DADD7` live on the stack.

The two-slot request is recognised by its return address, `0x004DB56D` or
`0x004DB097`. The single-slot requests come from `0x004DB0BC` and from the
inventory screen at `0x005DA0D8`.

### Taking an item away

`0x004DB910(id, count)` looks the item up itself, through `find_item`, then
decrements the slot (`0x004DC3E0`) and runs `organize`, with no accessor call
in between. Whatever position the search left the window at is still the one
when the count changes, so an item on another page is taken from the right
slot.

### When the six are tidied

`organize` (`0x004DA9D0`) clears what should not be there (fillers, ids with
nothing left of them), lays the two-slot items first and the single ones after
them. It writes the second half of a pair as id 180 with a count of **1**
(`0x004DAD3C`, `0x004DAD5C`); the mod once wrote 0, and every tidying changed
six that nobody had touched.

`0x004DC710` does both bags, and only five places call it: the three ways the
item screen opens (`0x005D75B2`, `0x005D7639`, `0x005D770B`), the exchange
(`0x004DE0AD`) and the ammunition split (`0x005E46BE`). Closing the screen
tidies nothing. The rest of the callers of `organize` do one bag right after
changing it: `add_item`, clearing a slot (`0x004DB270`), the removal above, the
reload, the shot and the routines of Combine.

What it clears, exactly: fillers; ids from `0x19` on with nothing left of them;
and of the weapons, which stay when they are empty, 14 (`0x004DAADE`) and those
with a limit of one, 13 and 15 (`0x004DAABC`).

It takes for granted that the rest fits. Among the plain six it always does:
"Use" is only offered on something being taken once `0x004DAFB0` has found
room for it (`0x005E12BD`), so a launcher written over its ammunition
(`0x004DDE20`, called at `0x005DAD61`; or `0x004DAF30` at `0x005DAC2A` for an
empty one, which changes its ammunition) has a slot next to it. Behind a window
that room can be on another page. Through v1.5.1, taking a grenade launcher and
combining it with grenades in a full page closed the game
(`re0hd.exe.9564.dmp`: the same assertion, `esi = 6`, from `0x005DC775`).

The mod looks at the six on the way in, whoever calls, and moves a single item
to another page if they need more than six slots: the last one, or the weapon
in hand if it is the only one, which stays in hand. No caller has a slot number
to be wrong about afterwards. The routine answers with a map of old slots to new
ones, and only `add_item` reads it (`0x004DB58D`), for the item it has just put
in; the slot in hand is read from the bag at the end of the routine itself
(`0x004DAE4C`), and again by the exchange after its swap (`0x004DE090`).

### Reading a crash without a debugger

`tools/mdmp.ps1` reads a Windows minidump (`%LOCALAPPDATA%\CrashDumps`):
modules, every thread's `eip`/`esp`, the exception and its context, a scan of
the crashing thread's stack for return addresses into the game or the mod, and
the printable strings on it. It is how the assertion above was found.

## Menu phases

`+0x294` in the menu object selects the handler through the table at
`0x5E5794` (`jmp [eax*4+0x5E5794]` at `0x005E1E9D`, twelve entries):

| Phase | Handler | What it is |
|---|---|---|
| 0 | `0x005E1EA4` | closed; opening plays the sounds and bumps the phase |
| 1 | `0x005E1ECF` | opening |
| 2 | `0x005E1F01` | **browsing the played half**: `0x005E1FE5`-`0x005E2313` steps `+0x2B4` |
| 3 | `0x005E296A` | the header tabs; `+0x2B0` is the tab cursor: 0 Partner, 1 Map, 2 Files, 3 Options, 4 Exit |
| 4 | `0x005E2F31` | a move between the parts of the screen |
| 5, 6 | `0x005E2F6C`, `0x005E2FA5` | the action submenu opening, then shown: Use, Equip, Combine, Examine, Leave, Exchange (table `0x5E57D8`) |
| 7 | `0x005E3B74` | exchange, partner side; `+0x2BC` moves, `+0x2B4` is frozen |
| 8 | `0x005E4469` | giving part of a pile: `+0x324` is how many, chosen by number |
| 9 | `0x005E4953` | the question "leave this item here?" |
| 0xA | `0x005E49F0` | the item being put down: see below |
| 0xB | `0x005E4BBA` | choosing the second item of a Combine: `+0x2B8` moves, `+0x2B4` holds the first item |

**Leave, and the bug it caused.** Choosing Leave (`0x005E3899`) shows the
question and sets phase 9 (`0x005E39AD`). The handler waits for the answer
and, on yes, asks for the played bag (`0x005E49A2`) and sets phase 0xA
(`0x005E49C8`). Phase 0xA asks for the bag again (`0x005E4A4F`), reads the id
and count of slot `+0x2B4`, creates that item in the world (`0x005E4B84`, to
`0x004DE500`), clears that slot (`0x005E4B91`, to `0x004DB270`) and goes back
to phase 2 (`0x005E4BAB`). The slot is a number the screen kept from phase 2,
so the six in view must not change in between.

From v0.1.2 to v1.5.0 the mod took phase 9 for the screen closing and brought
the window back to the equipped weapon while the question was up. An item
dropped from any other page left the item at the same place on the weapon's
page instead: a hookshot, a handgun. Every phase from 2 on now holds the
window still.

**When Leave is refused**, in the order it is asked (`0x005E3899`):

| Message | Why |
|---|---|
| `0x40` | a leech charm, 90 or 91 (`0x005DCA60`) |
| `0x2E` | the character is in no state to (`menu+0x28D`, question 10 of `0x004EC1E0` when the screen was opened) |
| `0x14` | an item that is never left (`0x004DCA70`), or no free spot on the floor near enough (`0x004DEC90`, its answer kept at `menu+0x398`, -1 for none) |
| `0x43` | no free entry in the table of things (`0x004DE4A0` answers 1) |
| `0x44` | ten things lying in the room already, the game's own among them (`0x004DED50`; it answers 2) |

The spots are the room's, and the one the game picks can be two metres away.
None of it looks at the bag. The table has 1000 entries for things lying about
and most of them are free (716 at the start of Leech Hunter), so the ten always
come first.

Confirming an item in phase 2 (`0x005E3825`) copies `+0x2B4` into `+0x2B8` as
the starting point of a second cursor and opens the submenu (phases 5, 6).
Choosing Combine enters phase 0xB, where `+0x2B8` is what moves and `+0x2B4`
keeps the first item; the combine code at `0x005D97A0` then writes counts
through `0x004DB8E0` at both. Watched live: in phase 0xB `+0x2B8` stepped
2, 4, 2, 4 and 3, 0, 3, 5, 4, 2 while `+0x2B4` stayed put, and `+0x2C5` (the
second cursor's column flag, seeded from `+0x2C4`) toggled with it. The
description switch at `0x5E582C` (indexed by phase minus two) reads `+0x2B4`
in phase 2 and `+0x2B8` in phase 0xB.

Both indices are visible slots, 0 to 5. That is the rule for the mod's
scrolling: the window under the played half slides freely in phase 2 only. In
any later phase the game already holds a slot number, and sliding the window
under it hands Use, Combine and Examine a different item than the one on
screen. While a second item is being chosen (phase 0xB), the mod holds the
row of `+0x2B4` in place and scrolls the other two rows over the rest of the
store, so the first item keeps its slot wherever the second cursor goes.

The row is held, and let go of, in the list's own step (`0x005E510E` and
`0x005E1E8E`), and when it is let go of the selection goes with the item it was
on. The mod's thread used to see to both, up to one of its looks later. With
that thread held back on purpose, a confirm right after a Combine across pages
opened the commands of one item over another, three times of three.

The first item is not always at `+0x2B4`, and then there is no row to hold
(`0x005DC4A2` to `0x005DC4E9`, and the same again in each routine of Combine).
With `+0x2C8` at 1 it is the personal one, `bag+0x34`. With the manager in mode 1
or 2 it is something still being taken, which "Use" on the question opens the
list over: its id is at `menu+0x390` and its count at `+0x394`, apart from any
bag.

`+0x290` says which of the menu's screens is running, through the table at
`0x5DCD90` (`0x005DCB60`): 0 the item list and the phases above, 1 Examine
(`0x005DD910`, its step at `+0x298`), 2 taking an item (`0x005E1020`, its step
at `+0x2A8`), 3 the partner's commands (`0x005E17E0`), 4 Files (`0x005DD090`),
5 the personal item (`0x005DCE10`), 6 waits for the fade, zeroes the cursors and
writes 7, which runs nothing. The phase keeps its value while another screen
runs: Examine runs with phase 6.

The three cursors leave the six for an instant. A press that goes past the
end writes the step first and wraps it after: `+0x2B4` at `0x005E2185` (`dec`),
`0x005E22BF` (`add 2`) and `0x005E22E9` (`inc`), `+0x2BC` at `0x005E3C76`,
`0x005E3D32`, `0x005E3E5F` and `0x005E3EBB`. Another thread can read -1, 6 or
7 there with nothing wrong. The mod took that for a menu that was gone, and
closed the box under the player.

One more consequence of sliding items under a still selection: the game never
lets the selection rest on the tail of a two-slot item (its moves pull it onto
the head at `0x005E2066` and note the column in `+0x2C4`), and examining the
tail asks the item table about the filler, id 180, which fails the bounds
assertion at `0x005F5ABE` and ends the game. After every scroll the mod checks
the slot under the selection and pulls it left the same way.

### How a visit ends, and what it leaves behind

`+0x2AC` says why the screen is closing, and is zero otherwise. 1 is the map
(`0x005E2E3F`) and 2 the options (`0x005E2EA9`), both chosen among the tabs. The
list steps aside for those and comes back with everything as it was:
`0x005DC140` zeroes `+0x2AC` and `+0x290` and touches nothing else. 3 is back to
the world (`0x005D84CF`), and is written in four places:

| Address | Way out | The phase afterwards |
|---|---|---|
| `0x005E3658` | "Exit" | 0 (`0x005E364E`) |
| `0x005E2829` | an item put where it belongs (the manager's mode is 3) | as it was |
| `0x005DCFCC` | the personal item, used on something | as it was |
| `0x005E178F` | the end of taking an item | 0, or as the list left it if "Use" was tried (`0x005E172D` starts it at 5) |

So a phase other than 0 does not say that the list is up.

`[0x00DCEBD0]+0x2C`, in the manager, is the step the whole visit is at (table
`0x5D8EFC`). Bit 0 of `menu+0x148` says that the screen is on show:
`0x00884560` writes it, and the screens above run only while it is set
(`0x005DCC09`). Both read twice a millisecond in a running game, 2026-12-28:

| Step | What happens | On show | `+0x290` | `+0x2AC` |
|---|---|---|---|---|
| 0 to 3 | getting ready | 0 | 7 | 0 |
| 4 | `0x005E7DF0`: the screen is opened, or shown again after the map or the options | set here | 7, then 0 or 2; 0 on the way back | 0 |
| 5, 6 | fading in, running | 1 | the screen | 0 |
| 7 | fading out | 1 | 7 | 1, 2 or 3 |
| 8, 9 | the map, the options | 1 | 7 | 1, 2 |
| 11, 12 | leaving | 1 | 7 | 3 |
| 13 | in the room | 0 | 7 | 3 |

The map opened straight from the room (modes 4 and 5) goes from step 3 to 7 and
never shows the screen, but does pass through `0x005DC140` on its way out
(`0x005D8531`). After it `+0x290` is 0 with `+0x2AC` 0, and a phase left behind
before that is still there. The next time the screen is opened, step 4 reads
exactly as it does when the list comes back from the map; only what came before
tells one from the other.

On step 11 the game compares the weapon each character holds with the one the
bag says is equipped: `0x005D7FA0`, called at `0x005D860F` and `0x005D8635`, asks
for the bag and hands its `+0x3C` to `0x004DB2F0`. With the window away from the
weapon that index is -1, which means nothing equipped, and the weapon is put
away.

That is what happened through v1.5.0. The mod went by the phase alone, so after
any way out but "Exit" it took the inventory for open while the player walked,
and left the window on the page where the list had it. Seen in the game: take an
item with the weapon on another page, choose "Use", go back, answer "Yes", and
the character's hands are empty.

### Searching the bag: `Bag::find_item` at `0x004DB130`

The mod's search sweep holds its store lock while calling this function, so
its call graph matters. It is closed: `0x004DD4D0` (item kind), the two
narrower searches `0x004DBD60` and `0x004DBDB0`, the assertion routine
`0x00401F50`, and `0x0059B8D0`, a nine-instruction leaf called from
`0x004DBE2E`. None of the mod's seven detours is reachable from it, so the
sweep cannot re-enter the mod on the same thread.

Twelve calls reach it, all direct (no pointer to it exists in code or data).
Two are the screen's own and are never swept for. Of the other ten only one
uses the slot number it gets:

| Return address | Who asks | Uses the slot |
|---|---|---|
| `0x004DB958` | `0x004DB910`, taking an item away | yes: `0x004DC3E0`, then `organize` |
| `0x004F33FB`, `0x004F3440` | a character holding a shaft key in its lock, **every frame** | no |
| `0x005060B4`, `0x005060FC` | the same, for the motion `0xA4` | no |
| `0x00564BD4` | the check of script entries of kind 10 (`0x00564AF0`), **every frame in the room** | no, only that it is 0 to 5 |
| `0x00579418` | the script command `item_check` | no |
| `0x0057AD38` | the typewriter, for a ribbon | no |
| `0x0060BAFE`, `0x0060F1BE` | spending the ribbon: they ask, then call `0x004DB910`, which searches again | no |

So the window is only left on the item for the first. For the rest it goes back
where it was: with it left there, the next question about the bag brought it
back to the weapon in hand, and the two that ask every frame had it going to
and fro sixty times a second, with nothing in hand as far as the view told for
most of each frame. Aiming and shooting worked all the same. The one entry of
kind 10 in the game is in room 12 of the train, and waits for the ice pick.

### Which callers may have the window moved

`first_empty` has four callers. Two place a two-slot item and one a single
item, all inside `add_item` and its helper, and none of them holds another
slot number across the call:

| Return address | Caller | Item |
|---|---|---|
| `0x004DB56D` | `Bag::add_item`, after `cmp eax, 2` | two-slot |
| `0x004DB097` | helper `0x004DAFB0`, after `cmp eax, 2` | two-slot |
| `0x004DB0C1` | helper `0x004DAFB0`, single path | single |
| `0x005DA0DD` | combine, `0x005D97A0` | leftover of a stack |

The fourth is different. The combine code distributes a stack over the six
visible slots, and if anything is left over it asks `first_empty` for a slot
(`0x005DA0D8`), writes the remainder there through `0x004DAF30`, and then goes
back to the source slot it saved at `[esp+0x7C]` (`0x005DA102`) to adjust that
slot's count. A window that moved during its `first_empty` would put that
adjustment on whatever slid under the saved slot. So the mod moves the window
only for the three `add_item` callers, recognised by return address, and
answers every other caller about the six slots in view.

`count_empty` likewise packs the store to make a pair fit only when asked by
`add_item`'s two-slot path, return addresses `0x004DB561` and `0x004DB08B`.
Its other two callers are the exchange.

### Exchanging two items

The handler is `0x005E3FC0` to `0x005E4445`. It holds the id chosen on the
played side in `ebx` (slot `[edi+0x2B4]`), the one on the partner's or the
box's in `esi` (slot `[edi+0x2BC]`), and their widths at `[esp+0x20]` and
`[esp+0x18]`. In order:

1. `0x005DCA60` says whether an item may be exchanged at all (message `0x3F`).
2. `count_empty` for the played bag (`0x005E41F7`), then for the other
   (`0x005E4204`), less one on a side whose chosen slot is empty. Only when
   the widths differ, and the side about to receive the two-slot item has
   nothing left, does it refuse, with message `0xC`.
3. `0x005DCA30`, asked both ways round (`0x005E4309`, `0x005E4317`): something
   that comes in numbers (32 to 41, 14 and 55), for an empty place or for more of
   the same, goes to phase 8, where the player says how many.
4. `0x004DDFC0` swaps the two slots, unequips a weapon that changed hands, and
   has both bags tidied (`0x004DE0AD`).

So the count has to be about the six in view, because the swap and the tidying
happen there. Up to v1.5.0 it was the emptiest page of the whole store. A
hunting gun exchanged for the last free slot of a page passed the count, did
not fit when the page was tidied, and the assertion closed the game: that was
the crash on storing the rifle in the box in the Hall. The mod now answers for
the page in view. When that page lacks only the second slot and another has
room, one single item of it moves there first, never the one chosen or half of
a pair, and the weapon in hand only if there is nothing else; `ebx` and `esi` still hold the two ids when
`count_empty` is entered, which is how it knows what is about to happen.

### Resting on a tail

The up-move checks the left neighbour of a right-column slot and pulls the
selection onto the head of a two-slot item (`0x005E2019`-`0x005E206C`, noting
the column in `+0x2C4`); the right-move steps over the whole item. The
down-move does neither (`0x005E20D6`-`0x005E2153`): from the right column it
lands on whatever is below, tail included.

Confirming there opens the actions of the filler, id 180: Use, Combine,
Examine, Leave and Exchange, without Equip (`0x005E28E6` picks them by the
id). They run off the table at `0x5E57D8`, by the numbers at `+0x330`:

| # | Action | Code | What it does with the selection, `+0x2B4` |
|---|---|---|---|
| 0 | Use | `0x005E3185` | looks up the item there (`0x005E3267`) |
| 1 | Equip | `0x005E36A1` | compares it with the slot in hand (`0x005E37C7`) |
| 2 | Combine | `0x005E3808` | copies it to `+0x2B8` (`0x005E382B`), phase 0xB |
| 3 | Examine | `0x005E3869` | nothing: goes to screen 1, which opens on the item |
| 4 | Leave | `0x005E3899` | looks up the item there (`0x005E38B7`) |
| 5 | Exchange | `0x005E3A48` | nothing: phase 7, with `+0x2BC` at zero |

Examine builds its viewer for the filler, whose keyframe lookup at
`0x005F5A90` finds no range and asserts at `0x005F5ABE`: the game closes
(`re0hd.exe.15876.dmp`). Replacing the save at `0x005E382B` covers Combine and
nothing else.

The game takes no confirm in the first two frames after the selection moves,
so at sixty frames a second the first one lands fifty milliseconds after a
step. The mod's thread looked every forty, and pulled the selection off the
tail in time unless something held that thread back: with it held on purpose,
six presses of six opened the filler's actions.

It is settled on the game's thread now, on both sides of the keys: at
`0x005E510E`, where every branch of the list's routine (`0x005E1D10`) ends and
the panel starts to be redone, and at `0x005E1E8E`, where the phase is read
before any key acts. Settled at the end of the step, a confirm is taken from
the third frame on, as after any other step. Settled only at the start of the
next one the selection moved twice, and the two frames without a confirm were
served twice.

The second cursor's own moves in phase 0xB have the same shape: the down-move
at `0x005E4CC9` adds two, refuses at six (`jge 0x005E510E`), reads the item
through the played-bag accessor and restores the right column from `+0x2C5`;
the up-move pulls onto a head at `0x005E4C99` and sets `+0x2C5`; the
right-move wraps at `0x005E4E1F`. The shared end at `0x005E510E` only
updates widgets: the game itself normalises nothing there, in any phase.

### Stepping out of the six

The down-move of each selection ends the same way, and all three can take the
selection past slot five:

| Selection | Slot | Belongs right | The `cmp eax, 1` | The `inc` |
|---|---|---|---|---|
| the list, phase 2 | `+0x2B4` | `+0x2C4` | `0x005E213C` | `0x005E2141` |
| second item, phase 0xB | `+0x2B8` | `+0x2C5` | `0x005E4D2F` | `0x005E4D34` |
| other half, phase 7 | `+0x2BC` | `+0x2C6` | `0x005E3D2D` | `0x005E3D32` |

It adds two, and if the byte says the selection belongs in the right column
and what is there takes one slot (`0x004DC820`, which answers 1 for the filler
too), it steps right with `inc` and clears the byte. That is one too many when
the selection is in the right column already: 3, 5, 6. The next read of the
item under it, `0x004DD640`, asserts on the bound at `0x004DD659` and the game
closes (`re0hd.exe.26492.dmp` and `.21044.dmp`: `esi = 6`, called from
`0x005E523A`).

The byte is set by the up-move onto a head (`0x005E206C`), cleared by the
left-move (`0x005E2243`), and *not* cleared by the right-move off a single item
(`0x005E22E9`). In phase 0xB and phase 7 the right-move does clear it
(`0x005E4E5D`, `0x005E3E79`), but choosing Combine copies the first selection's
byte into the second's (`0x005E3831`).

Walking every state of the list's selection by these rules, over every layout
of six slots, the game alone never leaves the six: nothing moves up onto the
bottom row, so the byte is never set there. With the window it does, two ways:

- the mod pulls the selection off a tail on the bottom row, which sets the
  byte: right, down until a two-slot weapon scrolls in under the selection,
  up, right, down. Reproduced in 1.5.1 with those keys alone;
- a scroll puts a single item under a selection the game itself had pulled.

`FF 87` (`inc [edi+..]`) made `09 87` (`or [edi+..], eax`, with `eax` 1 from
the comparison) at the three keeps the move the same from the left column and
harmless from the right one. By the same walk no state leaves the six then.

## What an item turns into

For telling an item that is gone from one that has become another.

**Examine** (`0x005DADD0`, called at `0x005DE890` and `0x005DEF84`; table
`0x5DAEAC`, targets `0x5DAE78`): 62 to 75, 65 to 107, 68 to 108, 69 to 109, 70
to 110, 73 to 111, 74 to 112, 88 to 130, 89 to 131, 103 to 113, 119 to 26, 122
to 58.

**Combine**, two tables of ids. At `0xCC7688`: 3+26=17, 4+26=19. At
`0xCC7758`: 57+59=60, 57+61=62, 58+59=61, 58+60=62, 63+105=106, 117+137=71,
128+139=140, 129+140=95, 130+132=121, 131+133=120. The herbs have their own at
`0xCC76E8`.

**Use** clears the slot (`0x005E34A5`) unless the item is 104, 106, 114 or 123
(`0x005E3489` to `0x005E349B`), or 102 or 127 (`0x005E3418` to `0x005E3424`).
Those two are taken together by event 22 (`0x00582CA0`).

Everything else that leaves a bag for good is taken by a room's script,
through `item_sub` (`0x00579520`).

## The script command table and the screen's mode

The game's event scripts call C++ handlers through a table in `.rdata` at
`0x00CD5C40`, twelve bytes per entry: handler, argument-format string, name.
The names are the only symbols this binary carries. The whole table starts at
`0x00CD57D8` and has 314 commands; a script names one by its number from
there, so the numbers below are 94 short of what a script holds
(`Sub_ReadyGet` is command 116). The entries that touch the inventory:

| Index | Handler | Name | What it does |
|---|---|---|---|
| 22 | `0x00568B80` | `Sub_ReadyGet` | prepares the sub-screen to hand an item over; `0x005D75D0` |
| 23 | `0x00568C20` | `Sub_ReadyGetParam` | the same with parameters |
| 24 | `0x00568D30` | `Sub_ReadySelect` | prepares it to pick an item for the script: `0x005D76E0`, **mode 3** |
| 25 | `0x00568DB0` | `Sub_ReadyTemp` | |
| 26 | `0x00568E30` | `Sub_GetResult` | reads what the player chose |
| 27 | `0x00568EB0` | `Sub_GetItem` | |
| 28 | `0x00569090` | `SubCall` | opens the sub-screen normally: `prepare_inventory` (`0x005D7550`), **mode 0** |
| 30 | `0x005691D0` | `SubItem` | |
| 63 | `0x0056C3D0` | `PlayerEquip` | |

"Sub" is the sub-screen: the inventory. Its manager, the object at
`[0x00DCEBD0]`, keeps the mode it was opened in at `+0x30`: 0 normal
(`0x005D75B7`, also written by the normal pause at `0x00609237`), 1 and 2
(`0x005D764D`, `0x005D765B`), 3 select-for-script (`0x005D7710`), 5 and 6
(`0x005D760B`, `0x005D7677`). The screen consults it constantly: in mode 3
the partner-command panel (phase 3) refuses every move and every confirm
(`0x005E2AA5`, `0x005E2B1E`, `0x005E2B80`), moving up from the top row
preselects entry 4 (`0x005E2094`), and Combine's second cursor starts at slot
0 instead of the first item (`0x005E381F`).

The manager also holds the "partner within reach" flag at `+0x25`, tested by
the partner-half validation (`0x005E3B9E`) and, at `0x005E299E`, by the whole
of phase 3, which takes another path when it is set.

### Using an item where one stands

"Use" is decided by the room's script, not by the bag. The script manager
`[0xDCBEBC]` keeps the scripts at `+0x110`. `0x0057E9F0(room, item)` says
whether anything in that room's script takes the item now, and
`0x0057EA30(room, item)` (called at `0x005E352E`) starts it. Both write the
item's id to `[0xDCBEBC]+0x5C`, where the script's own conditions read it, and
go over the entries of the script (`0x0057FDE0` counts them, `0x0057FD70` hands
out one). The room is the word at `[0x0061A2B0([0xDCBF40])+0x9914]`, written
once when the room is made (`0x0061E2A4`): the number of its first version, 4
in room 28.

An entry for an item is of kind 8 and carries two numbers: the surface to be
faced, or `-1` to ask nothing at this point, and the item. Its check
(`0x00564840`) also wants the room in phase 5, the inventory. The entry then
answers for itself: it begins with `SubItemJp` (command 65), which with the
inventory up jumps to a few commands that end in `SubItemRet`, and the item is
accepted when they leave 0. The films of the projector in room 39 ask there for
what the character has in front (`ResSurfFront`, the word at character
`+0x16E4`, `-1` for nothing). The game writes that word as the player moves, so
it stays as it was while the inventory is open.

The same check answers when a scene opens the inventory for the player to
choose something (`Sub_ReadySelect`, manager mode 3). There the list opens no
commands: confirming on an item is the "Use" itself.

No slot number goes along to the script, but the screen itself empties the slot
under the selection the moment the use is accepted (`0x005E34A5`, to
`0x004DB270` with the cursor `+0x2B4`), before the scene begins. That is the slot
of the six in view, so it is the right one on any page. Six items are spared:
the hookshot, the lighter, `0x7B` and `0x72` (`0x005E3489`), and the two shaft
keys, which take a path of their own (`0x005E34B6`): each fits one lock only,
`0x7F` the one at surface 1 and `0x66` the one at surface 2, whoever holds it.
The script's own `item_sub` (command 63) then finds nothing
left to take, unless there is a second one of it, and a scene that does not want
the item after all, or that asks whether to throw it away, hands it back with
`item_get`: the wrong leech charm (rooms 103 and 107), the blue keycard in room
2, the keycard in room 162.

Of the 47 entries where the story takes an item this way, 45 were gone through
in the game on 2026-12-28 with the item on the second page: the item leaves or
comes back as it should, nothing else moves, and control returns. The other two
are a shaft key at the lock of the other one (room 164) and are never accepted.

The game starts an event of the script with `0x0057F6F0([0xDCBEBC], room, offset,
entry number, -1)`. `0x0057F7E0(manager, room, offset)` starts one without its
number, and the game then stops at `0x0057D0E9` as soon as the character stands
on an entry that acts by itself. Rooms 18 to 35 are the train a second time, and
run the scripts of rooms 0 to 17.

### When the two are apart

Flag f0.48 says that the partner is around, f0.54 that they are not. Three
scenes split the pair:

| Where | What happens to the one who is gone |
|---|---|
| Basement of the training facility (room 65) | Held in the same room until the boss there is dead; the hand of whoever fell is emptied (`PlayerEquip`, `0x0056C3D0`) |
| Church (room 88) | Stays in the church while the other one has five minutes to get there; together again in room 91 |
| Cable car (room 102) | Taken out of the game by `SubDelete` (`0x0056FDD0`), until room 156 |

Only the third one leaves a bag that nobody asks for, through any number of
rooms and saves. The partner's entry waits under room 156 with the weapon that
was in their hand written down in it, and the bag must still say the same when
they are created again (`0x00512C60`): a hand changed in between closes the game
at `0x005120B2`.

Two scenes change who is played just to hand over an item, and change back: the
empty battery in room 161 always goes to Rebecca, the keycard in room 153 to
whoever is standing on the lift. If that one has no room, nobody gets it and it
stays there to be taken.

These were gone through on 2026-12-28 with twelve full slots on both sides, a
weapon of the second page in hand and the box in use, the reunion in the
basement included: it starts by itself once the enemy of kind 58 there is dead
(an entry of kind 39 of the script, `0x00567260`). Every slot, hand and personal
item was the same afterwards, other than the hand the basement empties.

### How the partner comes into the story

He is made in room 8, by the scene where she first sees him (`tr08`, `0x83E`):
`SetEnemyFlag f0.29 1` makes the character of entry 46, `PlayerEquip` leaves his
hand empty, and from there on he is the partner of someone who is elsewhere. The
scene in room 15 brings him over with `SubMove` (`0x0056AE20`), hands thirty
rounds for the handgun to whoever is played, and puts his handgun back in his
hand (`0x0057F5A0`).

That order matters. Without room 8 the game stops in room 15 with its own "No
SubPlayer". The script there has a line that would make him on the spot when
there is no partner, but it never runs: it compares the answer with -1, and
`CmpRegImm` (`0x00576960`) reads the number as unsigned, so nothing equals it.

### Characters in the same table

Whoever stands in a room has an entry in the table of what lies in rooms: the
kind at `+0xC` (2 Rebecca, 5 Billy, above that enemies and scenery), the weapon
or variant at `+0x10` (`0xFF`: by what is in hand, asked of the bag), the enemy
flag at `+0x14`, and `+0x41` set once it is dead, which is why it is not there
the next time (`0x00411BA3`). An entry follows its character from room to room,
and `+8` keeps the room it was made in. `SetEnemyFlag` makes the characters of
its flag at once, or takes them away, but only when the flag changes
(`0x0059C730`, then `0x004109F0` and `0x00410BB0`).

## Walks of the six that needed a hook (audit of 2026-12-15)

Every routine that walks the six slots sees only the window. An audit of the
list above against what is hooked found four that were not, each read in
full.

### Reloading: `0x004DB1D0` and `0x004DB6B0`

Both are `__thiscall(Bag*)` with no stack arguments, a plain `ret`, and the
answer in `al`. Both start from the equipped index at `+0x3C` and look the
weapon's id up in a table of dwords: `mov ebx, [eax*4+0xCC6918]; add ebx,
0x1F` (`0x004DB200`). Zero in the table means the weapon takes no ammunition;
otherwise the sum is the ammunition's item id. Neither looks at the personal
item or treats the filler specially.

`0x004DB1D0` only asks: a slot among the six with that id and a count that is
not zero (`0x004DB22D`, `0x004DB24B`). Its callers, all in the player's code
and all reaching the bag through `0x0050DC70`: `0x004EFFA9`, `0x004F75E2`
(asserts on a no), `0x004F7EAB`, `0x004F8597`.

`0x004F7EAB` is the partner thinking (`cPlayerSubThink`, vtable `0xCC99B8`,
method 5 at `0x004F7E30`): every frame the room is in phase 1, and never while
the inventory is up. It asks for the rounds in what is equipped first
(`0x004DB380`) and goes on only when there are none. For an empty hand, an
index of -1, that routine answers `0xFFFF`; `0x004DB1D0` asserts on it instead
(`0x004DB1DF`). So the two calls have to see the same hand. They do, because
nothing writes the index between them: the mod's own thread only moves the
window while the list is being browsed.

`0x004DB6B0` reloads: the matching slots are gathered, sorted by count
ascending, and poured into the weapon up to what `0x004DC880(id)` says it
holds (`[0xCC6E40 + id*4]` for ids below `0x38`, 10 for `0x5A` and `0x5B`, 1
otherwise). An emptied slot is zeroed (`0x004DB873`), a partial one
decremented (`0x004DB897`), the weapon's count set (`0x004DB8BA`), and
`organize` (`0x004DA9D0`) run if a slot was emptied. One caller,
`0x0050595C`, which does not read the answer.

Neither calls anything hooked: the assert, `0x004DC880`, and `organize`,
which calls only `0x004DC820`, `0x004DC880` and `0x004DD580`.

The hooks hold the weapon's row in view and slide the other two over the rest
of the store until the ammunition shows, then let the game's own routine run.

### Counting an item: `0x005AF2C0`

`int __stdcall(character_id, item_id)`, `ret 8`. Starts `mov ecx,
[0xDCBF44]`, the object the two bags live in, and calls the by-id accessor.
Answers zero outright when `[character+0x1030]` is not positive
(`0x00522DF0` is `mov eax, [ecx+0x1030]`): the played character when the id
is theirs (`0x005AF330`), the partner otherwise. Then sums the counts of the
slots whose id matches (`0x005AF3B8`, `0x005AF3D6`). Called from
`0x005AF8E0` at `0x005AF9E4` (character 2, item `0x5B`) and `0x005AF9F5`
(character 5, item `0x5A`); the sums go to `+0x2BC`, `+0x2C0` and `+0x2C4` of
a screen object, the result screen of Leech Hunter.

The mode counts the charms a second way: `0x004DD860` adds the same two sums
through `0x004DD6A0`, which reads the game's own two bags. The door at
`0x00552BE0` asks it for 90, and the end of the mode (`0x00403931`) for the total
its achievements go by.

### Equipping the partner: `0x0057F5A0`

`void()`. Fetches the partner's bag with `0x004DCA00`, walks the six for item
3 (`0x0057F61F`) and then for item 4 (`0x0057F64D`), and if the partner
exists equips the slot found: `0x0050DC70`, `0x004DB2F0(slot)`, then
`0x0050D870` on the partner. Case 13 of the switch at `0x00583260`, whose
callers are `0x0056AD21` and `0x0056ADC1`. It does not check the bag for
null.

### The full list (three passes, 2026-12-15)

Every routine found that walks the six slots, in the inventory module
(`0x004DA000`-`0x004DE100`) and outside it, and how each stands.

| Routine | What it walks for | Status |
|---|---|---|
| `0x004DB440` first_empty, `0x004DB480` count_empty | an empty slot, the number of them | hooked |
| `0x004DB130` find_item (with `0x004DBD60`; `0x004DBDB0` is a kind check, not a walk) | an item id | hooked: the window sweeps the store |
| `0x004DBC70` can_stack, then `0x004DC070` merge | piles with room | hooked: the window goes to the pile, and the pile ahead of the empty slots |
| `0x004DB1D0`, `0x004DB6B0` | ammunition for the equipped weapon | hooked: weapon row held, rest slid |
| `0x005AF2C0`, `0x004DD6A0` | total count of an item (the leech charms) | hooked: out-of-view piles added |
| `0x0057F5A0` | the partner's handgun, 3 then 4 | hooked: window moved first |
| `0x004DA9D0` organize | packs the six it is given | left on the six on purpose; sees first that they fit |
| `0x004DC300`, `0x004DC370` | copy a bag from and to a save record | the game's own bags; the side file carries the rest |
| `0x004DC540`, `0x004DDA30` | zero both bags, then the starting items | resets; the store starts over with them |
| combine, block at `0x005DA01C` | Molotov piles (`0x0E`) to top up with what was just made | not hooked: a pile on the other page is not joined, and a second pile appears. Nothing is lost |
| submenu handler `0x005E36A1`, loop at `0x005E3720` | the slot holding `0x0E` after an add that merged, to equip it | covered by can_stack, which leaves the window on that pile |

`0x004DDA30` takes the owner in `ecx`, zeroes both bags and adds fixed
starting items, choosing by `[[0xDCBE9C]+0x5C]` (0, 1 or 2). Its callers are
`0x00405460` and `0x00406430` (reached by jumps from `0x00405060`),
`0x0059CF60`, `0x0059DF90`, the constructor `0x004DC600`, and `0x0060F8F0`,
which the room manager calls only when that mode is 2. The value is what is
being played: 0 the story, 1 Leech Hunter, 2 the other (see "What is being
played"). Every one of these callers sets up a game that is about to begin;
none runs in the middle of one.

Everything else that takes a bag from an accessor was read and uses one slot,
by a cursor of the screen (`+0x2B4`, `+0x2B8`, `+0x2BC`), the equipped index
or the personal item, or passes the bag to one of the routines above.

`0x005E1148` (in `0x005E1020`, the screen that asks whether to take an item
just found) keeps the played bag in `ebx` across a virtual call that has
nothing to do with it, and at `0x005E12BD` passes it to the slot-finding
helper `0x004DAFB0` with the item and count from `+0x390` and `+0x394`. The
helper asks count_empty, first_empty and can_stack, all three hooked, so the
question "is there room for this" is answered over the whole store.

Three of the detours above are entered in the test suite rather than only in
the game: the two counts and the partner's handgun are called through their
stubs with a stand-in for the rest of the routine, two thousand rounds each,
checking the arguments, the answer, the stack and, for the handgun, every
register the routine's caller expects back. None of the three has been seen
firing in a played session yet.

## The inventory screen's widgets

The screen is laid out by `ui\20_sub\sub` (a `GUI` resource in
`arc\ui\sub_menu_<lang>.arc`), whose instances have names. The screen's
setup asks for them by number and keeps the pointers (`push <n>; mov ecx,
esi; call <get instance>; mov [esi+off], eax` from `0x005E59EA`):

| Offset | Instance | Name in the layout |
|---|---|---|
| `+0x408` | 7 | `iS_face_R`, the played character's portrait |
| `+0x40C` | 4 | `iS_face_L`, the partner's portrait |
| `+0x410` | 3 | `iS_condition_R`, the played character's condition |
| `+0x414` | 2 | `iS_condition_L`, the partner's condition |
| `+0x418` | 5 | `iS_dial` |
| `+0x430` | 6 | `i_arrow_next` |
| `+0x434` | `0x1D` | `Null_partner_window` |
| `+0x438` | `0x1E` | `iF_partner_window` |

Numbers are positions in the layout's instance list, counted from
`Null_main_menu` as zero. The first four are confirmed by `0x005E7C30`, which
drives `+0x410` and `+0x408` from the played character (`0x004EC780`) and
`+0x414` and `+0x40C` from the partner (`0x0096CD30`); the rest follow the
same count and have not been checked one by one.

On a widget, `0x00880D30(bool)` (`__thiscall`, `ret 4`) shows or hides it:
bit 0 of `[widget+0x54]`. `0x00880C70(sequence)` plays one of the layout's
named sequences. `0x005F0030(menu, widget, bool)` is the screen's own wrapper
for the first; with no partner, `0x005E7C30` uses it to hide
`Null_partner_window` and the partner's condition (`0x005E7DB9`).

Bit 3 of the same word is needed too, and does not last from one visit to the
next. Watched on 2026-12-28 with the nodes of a running game read once a
millisecond: closing the screen changes nothing; in the frame that opens it,
before the phase leaves 0, every node loses the bit (`0x1B` to `0x13`), and
two frames later the layout's own nodes have it back. A node added by hand
does not get it back, and whoever added it has to set it again.

`[menu+0x290]` tells what the middle of the screen shows: 0 the item list, 1
Examine, 2 taking an item, 4 Files. Leaving is 6 while the screen fades and 7
from then on (`0x005DCD78`, or straight to 7 at `0x005E668E`).

It cannot be trusted in the draw that opens the screen. `0x005E7DF0` draws
first (`0x005E7E33`) and writes the field after: 2 when the manager's mode
(`[0x00DCEBD0]+0x30`) is 1 or 2 (`0x005E7EEC`), 0 for any other
(`0x005E7EA8`). Until then it still holds 7, or 0 before the first visit. The
phase (`+0x294`) does not leave 0 while an item is being taken, unless "Use" is
chosen, so to whoever goes by it that draw is all there is to see.

The labels on the screen ("Partner", "Equipped") are textures
(`sub_text00_<lang>`), not text.
