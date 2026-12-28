<!--
The notes for the release being prepared. The GitHub release page is the
changelog; this file only holds the next entry until it is published:

    gh release create v<version> dist\*.zip --title "..." --notes-file docs\next-release.md

After publishing, replace everything below with the next version's notes.
-->

Fixes every way I found for items to go missing, and brings back the ones the
story needs if an earlier version lost them. If you play with more than six
slots or with the item box, please update.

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

## Changed since v1.5.0

- **Leaving an item puts down the one you chose.** With the item on another
  page than your weapon, the game could put down whatever sat at the same
  place on the weapon's page instead: a hookshot, a handgun.
- **The item you act on is the one in the picture.** Scrolling to look for the
  second item of a Combine and then going back left the pictures of one page
  over the items of another, so "Leave" or "Exchange" took an item you were not
  pointing at.
- **Your weapon stays in your hands.** Picking up an item after a look at
  "Use", or putting an item where a puzzle wants it, left the character empty
  handed if the weapon was on another page.
- **Loading a save keeps everything.** With one character alone, a save made
  right after shooting, reloading or combining could come back without the
  extra slots and with an empty item box. Saves that were already made that
  way now load in full.
- **Story items that went missing come back.** If you have had the hookshot,
  a key, a tablet or a gun there is only one of, still need it, and it is
  nowhere to be found, it returns after some seconds of walking around: to
  your inventory, or to the item box if there is no room. What you left on a
  floor stays there, and what the story already used does not come back.
  `RecoverItems=0` in `re0inv.ini` turns it off.
- **Storing a rifle no longer closes the game.** Exchanging a two-slot item
  for the last free slot of a page crashed it. The mod now makes room on that
  page first, and if there is none the game says so.
- **The item box no longer closes by itself** when the cursor goes past the
  edge of the panel. It was rare.
- **The slot counter is there every time you open the inventory**, and so is
  the box's title. They used to stay hidden after the first visit until you
  scrolled. The counter no longer covers Examine, Files or the picture of an
  item you are picking up.
- **Down scrolls only from the bottom row.** The press that brought you to the
  bottom row usually scrolled too, and a row went by unseen.
- **With the box switched off, what is in it follows your game** when you save
  to another slot.

About ink ribbons: F5 works without one, but if you carry any the game takes
one after the save, as it does at a typewriter. The readme used to say
otherwise.

## Technical

- Leave: phase 9 of the item screen (`0x005E4953`) is the question "leave this
  item here?", not the screen closing. The window went back to the equipped
  weapon while it was up, and phase 10 put down the slot number the screen had
  kept. Every phase from 2 on now holds the window still.
- Pictures: the panel is only drawn when `0x005E7240` runs, while the name of
  an item and every action come live from the bag. The mod notes which slots
  were on the panel at the last draw and has it drawn again when they are not
  the ones in view.
- Weapon in hand: only "Exit" puts the phase of the item list back to zero
  (`0x005E364E`). After any other way out the mod took the inventory for open,
  and the game, asking for the equipped weapon as it closed (`0x005D7FA0`), was
  told there was none. The mod now goes by the screen, the reason for closing
  and whether the screen is on show.
- Save: the game copies its own two bags into the slot (`0x004DDDD0`) after
  the mod is told of the save, and they held what the last accessor call had
  left. They are published again at that moment.
- Load: the slot is already in memory when the mod is told of the load, so the
  record is compared with the saved six on the spot. An exact match is used, a
  near one is merged with nothing dropped, and one of another save is left
  alone. The box no longer depends on the bags matching.
- Recovery: the game's table of objects (`[0xDCC010]`) says which items were
  ever picked up and which lie somewhere, and the story flags (`[0xDCC014]`)
  what each was used for. The list has 51 items, checked against the scripts
  of every room. It only acts while the player is in control, between two
  frames, and after five looks in a row agree.
- Exchange: `count_empty` answers the exchange handler (`0x005E41F7`,
  `0x005E4204`) for the page in view, which is where the game swaps and tidies
  the bag, instead of the emptiest page of the store.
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
