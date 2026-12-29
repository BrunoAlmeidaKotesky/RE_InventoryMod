<!--
The notes for the release being prepared. The GitHub release page is the
changelog; this file only holds the next entry until it is published:

    gh release create v<version> dist\*.zip --title "..." --notes-file docs\next-release.md

After publishing, replace everything below with the next version's notes.
-->

Saving with F5 no longer uses up an ink ribbon. That is the only change since
v1.5.3. Your saves need nothing: copy it over the old version and go on.

Quality-of-life improvements for **Resident Evil 0 HD Remaster** (Steam), as a
32-bit ASI plugin. Each one also ships on its own — **download one package
only**, they replace each other.

| Package | What it does |
|---|---|
| **RE0-QoL-Bundle** | All four, each switchable in `re0inv.ini` |
| **RE0-InventoryExpansion** | 12 inventory slots per character instead of 6 |
| **RE0-ItemBox** | An item box at every typewriter |
| **RE0-DoorSkip** | Door transitions cut to well under a second |
| **RE0-SaveAnywhere** | A key that opens the save screen anywhere, no ink ribbon needed or used |

## Install

Copy the contents of the zip into the game folder — the one with `re0hd.exe`,
usually `...\steamapps\common\Resident Evil 0`. That is the whole install: the
zip includes `dinput8.dll`, the Ultimate ASI Loader by ThirteenAG (MIT), which
loads the mod. If another mod already put one there, keep either.

No tool to run, no game files replaced. Installing over an earlier version is
the same copy; your `re0inv_saves.bin` stays as it is.

## Changed since v1.5.3

- **F5 uses no ink ribbon.** It never needed one, but if you carried any, a save
  still cost one, as it does at a typewriter. Now it costs nothing. Typewriters
  are as they were.

A save you made with F5 in an older version still loses that one ribbon when you
load it. From the next F5 on, none is lost.

## Technical

- The game takes the ribbon in two places, whoever asked for the screen: when it
  ends with a save made (`0x0060BAF9`), and when that save is loaded
  (`0x0060F1B9`), because it was written with the ribbon still in the bag.
- The bag now holds one ribbon more while the screen is up, and that is the one
  both of them take. It is in the save too, so the save is right with or without
  the mod. If the screen is closed without saving, the extra one is taken back on
  the first frame of play. Neither place is patched.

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
