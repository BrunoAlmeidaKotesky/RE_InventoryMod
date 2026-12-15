<!--
The notes for the release being prepared. The GitHub release page is the
changelog; this file only holds the next entry until it is published:

    gh release create v<version> dist\*.zip --title "..." --notes-file docs\next-release.md

After publishing, replace everything below with the next version's notes.
-->

The item box now looks and moves like a box: it has its own title and slot
counter, and the arrows walk into it and back. Reloading, and a few counts
the game makes, now see the whole inventory instead of the six slots on
screen.

Quality-of-life improvements for **Resident Evil 0 HD Remaster** (Steam), as a
32-bit ASI plugin. Each one also ships on its own — **download one package
only**, they replace each other.

| Package | What it does |
|---|---|
| **RE0-QoL-Bundle** | All four, each switchable in `re0inv.ini` |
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

## Changed since v1.0.2

- **The box says it is the box.** With the box open, the left side used to
  show the partner's portrait and health, and it was easy to take it for the
  partner's inventory. It now shows the title ITEM BOX and a counter such as
  `7-12 / 24`: the slots on screen, out of how many the box has.
- **A counter for your own inventory.** With more than six slots, a small
  `1-6 / 12` next to your panel follows the scrolling.
- **Arrows into the box and back.** With the box open, press left from the
  left column of your inventory and the cursor walks into the box; confirm
  on a slot there and the two swap. Start from an empty slot of yours to
  take something out. Press right on the box's right edge, or cancel, to
  walk back. The Exchange command still does the same thing. While the box
  is open, left no longer goes to the Personal item; it is back as soon as
  the inventory is closed.
- **Reloading finds ammunition on the other page.** With the weapon on one
  page of the inventory and its ammunition on another, the game said there
  was nothing to reload with. It now reloads from wherever the ammunition
  is.
- **Leech Hunter counts every charm.** The running total, and the check for
  having found all hundred, only counted the charms in the six slots on
  screen.
- **A partner handed a handgun by the story gets it** even when that handgun
  is on the other page of their inventory.

Known and harmless: mixing a Molotov cocktail while your pile of them is on
the other page starts a second pile instead of adding to the first. Nothing
is lost.

Played together with Fusion Fix for this release: box, inventory, doors and
saving all behaved. The note from v1.0.2 still holds: keep only one of the
two door skips switched on.

## Technical

- Reload: detours over `0x004DB1D0` (is there ammunition for the equipped
  weapon) and `0x004DB6B0` (load it). Each lets the game answer first; if it
  finds nothing among the six, the weapon's row is held in place, the rest
  of the window is slid to each position that shows the ammunition named by
  the table at `0x00CC6918`, and the game is asked again.
- Counts: detours over `0x005AF2C0` and `0x004DD6A0`. The game's own sum of
  the six is kept and the piles outside the window are added, respecting the
  game's own early zero (`+0x1030` of the character not positive).
- Partner handgun: before `0x0057F5A0` walks the partner's six for item 3,
  then 4, the window is moved onto the one it would choose.
- Box screen: the partner's portrait and condition widgets (`+0x40C`,
  `+0x414` of the menu) are hidden through the game's own `0x00880D30`, and
  three `cGUIObjText` nodes are made with the game's factory `0x0089AA70`
  under the same parent, so the text is drawn by the game in its own font.
- Arrows: three patches in the menu's state machine `0x005E1D10`. Left in
  the browsing phase (`0x005E2158`) jumps to the Exchange command's own
  handler `0x005E3A48`; cancelling (`0x005E50F7`) and right on the box's
  right edge (`0x005E3E1A`) leave the way a finished exchange does
  (`0x005DC270`, phase 2) instead of returning to a submenu that was never
  opened. Entered through the submenu, nothing changes.
- Every routine of the game that walks the six slots was listed and
  classified; the table is in `docs/game-internals.md`. The stubs of the two
  counts and of the partner's handgun are exercised in the test suite, since
  none of the three has been seen firing in a played session yet.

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
