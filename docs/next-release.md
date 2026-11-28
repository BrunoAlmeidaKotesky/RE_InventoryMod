<!--
The notes for the release being prepared. The GitHub release page is the
changelog; this file only holds the next entry until it is published:

    gh release create v<version> dist\*.zip --title "..." --notes-file docs\next-release.md

After publishing, replace everything below with the next version's notes.
-->

Save anywhere now comes switched on in the bundle too. Everything else is
[v1.0.0](https://github.com/BrunoAlmeidaKotesky/RE_InventoryMod/releases/tag/v1.0.0):
the fix for Billy coming back with only six slots, automatic backups, and
save anywhere as a fourth mod.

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

## Changed since v1.0.0

- **Save anywhere is on by default in the bundle.** Press F5, or click both
  sticks of a controller together, and the save screen opens. If you would
  rather not have it, set `SaveAnywhere=0` in `re0inv.ini`.
- If you install over v1.0.0 and keep your old `re0inv.ini`, the setting in
  it stays as you left it.

## Technical

- `SaveAnywhere` defaults to on in every build that includes the feature,
  both in the packaged ini and when the ini has no such line.
- No change to any hook.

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
