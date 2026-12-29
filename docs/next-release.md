<!--
The notes for the release being prepared. The GitHub release page is the
changelog; this file only holds the next entry until it is published:

    gh release create v<version> dist\*.zip --title "..." --notes-file docs\next-release.md

After publishing, replace everything below with the next version's notes.
-->

Fixes four ways the game could close or freeze from the inventory, and stops F5
from saving at moments the game itself would not allow. Your saves need nothing:
copy it over the old version and go on.

Quality-of-life improvements for **Resident Evil 0 HD Remaster** (Steam), as a
32-bit ASI plugin. Each one also ships on its own — **download one package
only**, they replace each other.

| Package | What it does |
|---|---|
| **RE0-QoL-Bundle** | All four, each switchable in `re0inv.ini` |
| **RE0-InventoryExpansion** | 12 inventory slots per character instead of 6 |
| **RE0-ItemBox** | An item box at every typewriter |
| **RE0-DoorSkip** | Door transitions cut to well under a second |
| **RE0-SaveAnywhere** | A key that opens the save screen anywhere, no ink ribbon needed |

## Install

Copy the contents of the zip into the game folder — the one with `re0hd.exe`,
usually `...\steamapps\common\Resident Evil 0`. That is the whole install: the
zip includes `dinput8.dll`, the Ultimate ASI Loader by ThirteenAG (MIT), which
loads the mod. If another mod already put one there, keep either.

No tool to run, no game files replaced. Installing over an earlier version is
the same copy; your `re0inv_saves.bin` stays as it is.

## Changed since v1.5.1

- **Going down past a two-slot item no longer closes the game.** With a rifle or
  the hookshot on the bottom row, going down over its right half and then up,
  right and down crashed it. This has been there since the first versions.
- **Examining a two-slot item right after moving down to it no longer closes the
  game.** Rare, and more likely on a busy computer.
- **Picking up a two-slot weapon and combining it on the spot no longer closes
  the game** when the page it goes to is full. Something else on that page moves
  to another one to make room.
- **The inventory no longer freezes after you enter the item box with the left
  arrow.** It happened if you had picked something up through "Use" before: the
  next item you confirmed got no answer.
- **F5 no longer saves when it should not.** With a countdown running, the save
  came back without it; in the moment before the death screen, it came back with
  a dead character; and it could open in the middle of a scene. If F5 does
  nothing, wait until the moment is over. Enemies in the room do not stop it.
- **The item box only opens over the inventory.** Near a typewriter, Home or a
  click of the left stick could open it unseen while you were walking, and your
  partner's side then showed the box the next time you looked.
- **What you pick up joins the pile you already have** when there is an empty
  slot before it. It used to start a second pile.
- **Quick taps count.** A short press of Down on the bottom row could get lost,
  and with the two characters on different pages a few of them did nothing.
- **After a Combine, the commands belong to the item you are pointing at.**
  Confirming very quickly could open those of another one.

## Technical

- Right column: stepping back onto the right half of a pair was an `inc` that only
  works with the selection still on the left. In each of the three lists it is
  now an `or` with the 1 already in the register (`0x005E213C`, `0x005E4D2F`,
  `0x005E3D2D`).
- Down on the bottom row: the game's own refusal of the key (`0x005E20E2`,
  `0x005E4CD5`, `0x005E3CA5`) is what scrolls now, not a look at the keyboard every
  40 ms. Settling the selection on a pair, and holding a row still during a
  Combine, moved to the game's thread as well.
- Pairs on a full page: the game's tidying of the six (`0x004DA9D0`) ends the
  process when they do not fit. Everything that changes a bag goes through it, so
  room is made there.
- Item box by arrow: leaving the box closes the last command list by its number
  (`menu+0x32C`), and lists 8 and 9 never finish closing outside a pickup. Going
  in by arrow now leaves a number there that is no list.
- Searching the bag (`0x004DB130`): only the routine that takes an item away uses
  the slot it is told, so for every other caller the window goes back at once.
  Two of them ask on every frame, for a shaft key and for the ice pick, and had
  the mod writing sixty lines a second to its log.
- F5: the same questions as the typewriter (`0x0057A9D0`) and the inventory
  button (`0x00608B40`), except for the one about enemies.
- The facts behind all of these are in `docs/game-internals.md`.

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
