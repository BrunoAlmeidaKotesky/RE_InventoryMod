<!--
The notes for the release being prepared. The GitHub release page is the
changelog; this file only holds the next entry until it is published:

    gh release create v<version> dist\*.zip --title "..." --notes-file docs\next-release.md

After publishing, replace everything below with the next version's notes.
-->

Version 1.0.0. Fixes for lost items, automatic backups in case anything is
ever lost again, and a fourth mod: **save anywhere**. **If Billy came back
from the cable car section with only six slots, this is the fix.**

Quality-of-life improvements for **Resident Evil 0 HD Remaster** (Steam), as a
32-bit ASI plugin. Each one also ships on its own — **download one package
only**, they replace each other.

| Package | What it does |
|---|---|
| **RE0-QoL-Bundle** | All four, each switchable in `re0inv.ini`. Save anywhere starts switched off |
| **RE0-InventoryExpansion** | 12 inventory slots per character instead of 6 |
| **RE0-ItemBox** | An item box at every typewriter |
| **RE0-DoorSkip** | Door transitions cut to well under a second |
| **RE0-SaveAnywhere** | A key that opens the save screen anywhere, no ink ribbon |

## Install

Copy the contents of the zip into the game folder — the one with `re0hd.exe`,
usually `...\steamapps\common\Resident Evil 0`. That is the whole install: the
zip includes `dinput8.dll`, the Ultimate ASI Loader by ThirteenAG (MIT), which
loads the mod. If another mod already put one there, keep either.

No tool to run, no game files replaced. Installing over an earlier version is
the same copy; your `re0inv_saves.bin` stays as it is.

## Changed since v0.1.5

- **Save anywhere.** Press F5, or click both sticks of a controller together,
  and the game's own save screen opens: no typewriter, no ink ribbon. It only
  answers while you are walking around in control. In the bundle it is off
  until you set `SaveAnywhere=1` in `re0inv.ini`; it is also a download of
  its own, already switched on. The game only has names for rooms with a
  typewriter, so the save is listed under the save room you are in, or the
  last one you were in.
- **A partner who was away no longer comes back with only six slots.** In the
  part of the game where Billy and Rebecca are separated for a long time,
  what Billy carried in his extra slots could be gone when the two met again.
- **Automatic backups.** The mod now keeps copies of your save in a
  `re0inv_backups` folder inside the game folder: one from when the game was
  started and one after every save, the last ten by default. If something you
  were carrying disappears, you can go back — the README has the five steps.
  `Backups=0` in `re0inv.ini` turns it off.
- **Pickups join the pile you already have.** Picking up ammunition while the
  matching pile was on the other page started a second pile. The same
  happened to the charms in Leech Hunter.
- **Keys typed in other programs no longer reach the mod.** With the game in
  the background, Page Up, Page Down or Home pressed anywhere else scrolled
  the inventory or opened the box.
- **If the mod seems to do nothing at all**, the README now says what to
  check first. On Windows 11 it is usually Smart App Control blocking it.

## Technical

- `feature::save_anywhere`: does what the game's two own save paths do
  (`0x0057AE0C` and `0x0057F4F4`): writes the label byte at `[0xDCC018]+0x28`
  and asks the room manager at `[0xDCBEB4]` for phase 6 through
  `set_room_phase`. Only while the current phase is 1 and none is pending.
  The key is read on the mod's thread; the two writes are made from inside a
  bag accessor, on the game's. The label is that of the save room the player
  is in or was last in, from a table of the twenty-two rooms whose scripts
  carry `save_point`, and until then that of the slot last loaded; the game
  does not restore that byte on load.
- A new package, `RE0-SaveAnywhere`, built with the `saveanywhere` feature
  alone. It installs the accessor hooks with the game's own six slots passed
  straight through, as the item-box-only package already does.
- `store::registry`: a staged restore's lifetime starts at its first offer to
  a bag instead of at the load. With no partner in the party the original
  accessor at `0x004DCA00` answers null, so the partner's record was never
  offered, expired after sixty seconds, and the next save — written from the
  live stores only — dropped it from the slot's record.
- `registry::snapshot` carries forward every staged record that has not been
  applied and has no live store. The game's own sweep of its twenty slots at
  startup no longer stages anything.
- Every candidate record for a bag gets its first offer in the same look, so
  a second matching record cannot replace the first one a frame later.
- New entry hook on `0x004DBC70`, the check the slot-finding helper
  (`0x004DAFB0`) makes before `Bag::add_item` merges into existing piles; it
  shows the window at each position until the game's own check finds room.
  It does not sweep when the store holds no pile of the item out of view, nor
  while the inventory screen is in an interactive phase.
- `save::backup`: pairs of `data0.bin` and `re0inv_saves.bin` copied on the
  mod's own thread, after the game's file has been rewritten and left alone
  for two seconds. The save is located through the Steam client module loaded
  in the process. Identical copies are skipped; pruning is never recursive.
- `core::input`: key state is only read while the foreground window belongs
  to the game's process, and a key held across the return to the game is not
  a fresh press.
- Log: every line is stamped with the seconds since the game started; when
  a partner leaves and rejoins the party; and, when the game rewrites a bag
  and no side record answers for it, which items were lost.
- Debug only (`Probe=1`): `PartnerUnseen`, toggled by F6.
- `tools/savelab` reads, edits and swaps the game's save file and the mod's
  side file; `tools/game.ps1` runs the game for a test muted and off the
  primary monitor. `docs/game-internals.md` has the save file's real layout
  and how the save screen is opened.

## Before you play

Back up your save. It lives at
`%ProgramFiles(x86)%\Steam\userdata\<your-id>\339340\remote\data0.bin`.

Supported build: `MasterRelease Jan 28 2025 16:45:59`. On any other build the
mod loads, says so in `re0inv.log`, and patches nothing.

Cannot run alongside [re0box](https://github.com/descawed/re0box) — both hook
the same inventory code, including the save and load sites. With both
installed, what you put in the extra slots is not kept.

If something goes wrong, send `re0inv.log` from the game folder, copied right
after it happened and before launching the game again — the mod overwrites it
on every launch. If the game froze rather than closed, wait about fifteen
seconds before closing it and attach `re0inv_hang.dmp` and `re0inv_hang.txt`
too.

## Uninstall

Delete `scripts\re0inv.asi`, `re0inv.ini`, `re0inv.log`, any `re0inv_hang.*`
and `nativePC\arc\message\msg_*_inv.arc`; `dinput8.dll` too, unless another
mod uses it. Keep `re0inv_saves.bin` and `re0inv_backups` if you plan to
reinstall; they hold the items the mod stored for you and your backups.

---

*Português: veja o [README.ptbr.md](https://github.com/BrunoAlmeidaKotesky/RE_InventoryMod/blob/master/README.ptbr.md)
e o README.txt dentro do zip, que é bilíngue.*

No Capcom assets are distributed in these packages. You must own the game.
