# RE0 QoL

*Em português: [README.ptbr.md](README.ptbr.md)*

Four small mods for **Resident Evil 0 HD Remaster** on Steam. Install all
of them or only the one you want.

- **Inventory expansion**: 12 slots per character instead of 6. The panel
  still shows 6 at a time, you scroll to see the rest. The count is yours to
  pick: `Slots=8` in `re0inv.ini`, any even number from 6 to 32 (an odd
  number is rounded up).
- **Item box**: every typewriter has an item box, like the other games in
  the series.
- **Door skip**: removes the door animation between rooms.
- **Save anywhere**: a key opens the save screen wherever you are, with no
  typewriter and no ink ribbon needed.

The mod also keeps backups of your save on its own, so a lost item can be
brought back. And if something the story needs goes missing, it notices and
gives it back to you.

Nothing in the game folder gets replaced. The extra slots and the box are
saved in a separate file next to the game (`re0inv_saves.bin`) and the game's
own save files are left alone. Worst case, if the mod breaks, you lose what
was in the extra slots or in the box, not your progress.

This is a beta. I have only tested it on my own machine. Back up your saves
before trying it, they live in `...\Steam\userdata\<your id>\339340\remote`.

## Requirements

- Resident Evil 0 HD Remaster on Steam, current build (Jan 28 2025). On any
  other build the mod loads, writes a line in `re0inv.log` saying so, and
  changes nothing.
- Nothing else. The Ultimate ASI Loader (`dinput8.dll`) comes in the zip.

## Install

Download one zip from the
[latest release](https://github.com/BrunoAlmeidaKotesky/RE_InventoryMod/releases/latest):

| Zip | What's in it |
|---|---|
| `RE0-QoL-Bundle` | All four. Each one can be turned off in `re0inv.ini`. |
| `RE0-InventoryExpansion` | Only the 12 slots |
| `RE0-ItemBox` | Only the item box |
| `RE0-DoorSkip` | Only the door skip |
| `RE0-SaveAnywhere` | Only save anywhere |

Extract it into the game folder, the one with `re0hd.exe` in it (usually
`C:\Program Files (x86)\Steam\steamapps\common\Resident Evil 0`). That's it.

If you already have a `dinput8.dll` from another mod, keep whichever, it's
the same loader. Steam's "verify integrity of game files" won't complain,
no original file is touched.

## How it works in game

**Scrolling the inventory.** With the cursor on the bottom row, press down
once more and the panel scrolls. Clicking the right stick, or Page Up / Page
Down on keyboard, scroll too. It wraps around at the end. A small counter
next to the panel, like `7-12 / 12`, says which slots you are looking at.

**Item box.** Use a typewriter and there is a new option in its prompt. The
box opens on the left, where the partner's inventory usually is, under the
title ITEM BOX and its own counter. To move something, put the cursor on it
(or on an empty slot, to take something out) and press left: the cursor
walks into the box, and confirming on a slot there swaps the two. Press
right on the box's right edge, or cancel, to walk back. The Exchange command
does the same thing and still works. If you are next to a typewriter with
the inventory open, Home (or clicking the left stick) also opens the box. It
closes when you close the inventory.

**Combine.** The row with the first item you picked stays on screen while
the rest scrolls, so the second item can be on any page.

**Save anywhere.** Press F5, or click both sticks of a controller at the
same time, and the game's own save screen opens. It only answers while you
are walking around in control: not during a door, a message, a scene or the
inventory, and not while a countdown is running. It needs no ink ribbon and
uses none up, however many you carry; a typewriter still takes one. If you
would rather pay for it, set `SaveNeedsRibbon=1` in `re0inv.ini`: then you need
an ink ribbon to save this way and it gets used up. `SaveAnywhere=0` turns it
off, and `SaveKey` changes the key. The game only has names for rooms with a
typewriter, so the entry in the save list is labelled with the save room you
are in, or the last one you were in.

**Lost story items.** The hookshot, the keys, the tablets, the guns there is
only one of: if you have had one, still need it, and it is nowhere (nobody
carries it, it is not in the box and not on any floor), it comes back after
some seconds of walking around. It goes to whoever you are playing, or to the
item box when there is no room, or to your partner. An item you left
somewhere stays where you left it, and one the story already used does not
come back. `RecoverItems=0` turns this off. It is in the bundle and in the
inventory and item box packages.

**Settings** are in `re0inv.ini`. Every setting has a comment next to it.
`Mod=0` turns everything off without uninstalling.

## Something broke?

Look at `re0inv.log` in the game folder first.

**The mod does nothing and there is no `re0inv.log` at all** (or it has an old
date): Windows blocked the mod before it could start. On Windows 11 this is
usually Smart App Control, which refuses files that are not digitally signed
and says nothing about it. It has no per-file exception; the mod only loads
with it turned off (Windows Security > App & browser control > Smart App
Control). That is your call to make, not something the mod can work around.

**Items vanish:** update to 1.5.1 or later first. Older versions could lose
items when a save was loaded or when one was left on the floor. A save that
already lost something the story needs gets it back. If it still happens,
check that `scripts\re0box.asi` is not in the game folder; the two mods
cannot run together.

If the game freezes, don't close it right away. Give it about 15 seconds:
the mod notices the freeze and writes `re0inv_hang.dmp` and
`re0inv_hang.txt` next to the game. Without those I can't tell where it got
stuck. Open an
[issue](https://github.com/BrunoAlmeidaKotesky/RE_InventoryMod/issues) and
attach them together with the log.

## Getting something back

The mod keeps copies of your save in `re0inv_backups`, inside the game folder:
one from when the game was started and one after each save, the last ten by
default. Each is a folder named by date and time with two files in it.

Items the story needs come back by themselves. For anything else that goes
missing:

1. Close the game.
2. Pick the folder from before it went missing.
3. Copy its `data0.bin` over the one in
   `...\Steam\userdata\<your id>\339340\remote`.
4. Copy its `re0inv_saves.bin` over the one in the game folder.
5. Start the game. If Steam asks which save to keep, choose the local one.

`Backups=0` in `re0inv.ini` turns this off, and `BackupsKept` changes how many
are kept.

## Uninstall

Before removing the mod, move anything you want to keep into the first six
slots. The extra slots and the box are not part of the game's save, so the
game won't see them once the mod is gone.

Then delete from the game folder:

- `scripts\re0inv.asi`
- `re0inv.ini`, `re0inv.log`, `re0inv_hang.dmp`, `re0inv_hang.txt`
- `nativePC\arc\message\msg_*_inv.arc` (the typewriter text the mod generated)
- `dinput8.dll`, unless another mod uses it

`re0inv_saves.bin` holds the mod's items. Keep it if you might reinstall.

## Known limitations

- Does not work together with [re0box](https://github.com/descawed/re0box).
  Both mods hook the same part of the game, pick one.
- Only one zip variant at a time. Installing a second one over the first
  replaces it.

## Building from source

Rust, 32-bit GNU target:

```
rustup target add i686-pc-windows-gnu
tools\build.ps1
```

`tools\release.ps1` produces the zips. Notes on the game's internals
(addresses, structures, what reverse engineering turned up) are in
[docs/](docs/).

## Credits

- [Ultimate ASI Loader](https://github.com/ThirteenAG/Ultimate-ASI-Loader)
  by ThirteenAG, shipped unmodified in each zip under its MIT license
  (`LICENSE-Ultimate-ASI-Loader.txt`).
- [re0box](https://github.com/descawed/re0box) by descawed, the first item
  box mod for this game. It was my reference for how the game handles the
  inventory. No code from it is used here; it has no license, so all rights
  stay with its author.

The releases contain no files from the game. The mod reads what it needs from
your own installation. It does not touch Steam's DRM and needs a legit copy.
Resident Evil is a Capcom trademark and this project is not affiliated with
Capcom.

Code is under the [MIT license](LICENSE).
