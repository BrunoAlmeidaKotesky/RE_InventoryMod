//! Replacements for the accessors that hand out a character's bag.
//!
//! These are the hinge of the whole design. The game asks for a bag every time
//! it needs one — including once per frame while drawing the inventory panel —
//! and uses whatever comes back. Answering with a bag this mod owns is what
//! makes a larger inventory visible; nothing else does, because changing memory
//! the accessor did not point at changes nothing the game reads.
//!
//! Each original does the same three things: read a global holding the current
//! characters, ask it which character this is, and return that character's bag
//! at `+0x20` or `+0x60` of the object it was called on. The two differ only in
//! which character they ask about.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::OnceLock;

use crate::core::logging::{log_debug, log_info, log_warn};
use crate::game::addresses::Addresses;
use crate::game::call::thiscall0;
use crate::store::registry;

/// Character ids whose bag lives at `+0x20`.
const FIRST_BAG_IDS: [i32; 3] = [1, 2, 3];
/// Character ids whose bag lives at `+0x60`.
const SECOND_BAG_IDS: [i32; 2] = [5, 7];

const FIRST_BAG_OFFSET: usize = 0x20;
const SECOND_BAG_OFFSET: usize = 0x60;

/// Where the two bags are in the object that holds them.
pub const BAG_OFFSETS: [usize; 2] = [FIRST_BAG_OFFSET, SECOND_BAG_OFFSET];

/// What the originals return for an id they do not recognise.
const NO_BAG: usize = 0;

/// Addresses the replacements need, filled in at install time.
///
/// A `OnceLock` rather than a `static mut`: these are read from the game's
/// thread while the installing thread is still running, and a plain mutable
/// static read across threads is a data race no comment can make safe.
static RESOLVED: OnceLock<Addresses> = OnceLock::new();

/// Records the addresses. Later calls are ignored.
pub fn set_addresses(addresses: &Addresses) {
    let _ = RESOLVED.set(*addresses);
}

fn addresses() -> Option<Addresses> {
    RESOLVED.get().copied()
}

/// Entry stub for the accessor that returns the played character's bag.
///
/// # Safety
/// Reached only through the detour over the original, so `ecx` holds the object
/// owning the bags and the caller expects the result in `eax`.
#[unsafe(naked)]
pub unsafe extern "C" fn player_bag_stub() {
    core::arch::naked_asm!(
        "push ecx",
        "call {handler}",
        "add esp, 4",
        "ret",
        handler = sym player_bag,
    )
}

/// Entry stub for the accessor that returns the partner's bag.
///
/// # Safety
/// Same contract as `player_bag_stub`.
#[unsafe(naked)]
pub unsafe extern "C" fn partner_bag_stub() {
    core::arch::naked_asm!(
        // The return address, so the handler can tell a question asked by the
        // inventory screen from one asked out in the world.
        "push dword ptr [esp]",
        "push ecx",
        "call {handler}",
        "add esp, 8",
        "ret",
        handler = sym partner_bag,
    )
}

/// Entry stub for the accessor that takes the character id as an argument.
///
/// This is the one the rest of the game reaches for. It has thirty direct
/// callers, and the wrapper at `0x0050DC70` calls it too, so hooking it here
/// covers every path that was still seeing the game's own bag — including the
/// one that hands out items at the start of a game.
///
/// # Safety
/// Reached only through the detour over the original: `ecx` holds the object
/// owning the bags, the character id is the single stack argument, and the
/// callee removes it.
#[unsafe(naked)]
pub unsafe extern "C" fn character_bag_stub() {
    core::arch::naked_asm!(
        // Arguments in reverse: the return address, the id, then the object.
        // Nothing has been pushed yet, so the id is at [esp+4] and the return
        // address at [esp]; each push shifts what follows.
        "push dword ptr [esp]",
        "push dword ptr [esp + 8]",
        "push ecx",
        "call {handler}",
        "add esp, 12",
        // The original is __thiscall with one stack argument, so it cleans it.
        "ret 4",
        handler = sym character_bag,
    )
}

extern "C" fn character_bag(owner: usize, character_id: i32, called_from: usize) -> usize {
    let result = std::panic::catch_unwind(|| {
        if owner == 0 || !owner.is_multiple_of(4) {
            return NO_BAG;
        }

        // The inventory screen reaches the other half through this accessor as
        // well as through `partner_bag`, and moving an item between the halves
        // is one of the paths that does. Answering with the partner's real bag
        // here is what made a transfer into the box land on the partner.
        if let Some(view) = box_for(character_id, called_from) {
            return view;
        }

        let Some(offset) = offset_for_id(character_id) else {
            return NO_BAG;
        };

        if partner_unseen() && played_offset().is_some_and(|played| played != offset) {
            return owner + offset;
        }

        // Safety: the game was about to return this address itself.
        let view = unsafe { registry::view_for(owner, offset) };

        if view.is_null() {
            return owner + offset;
        }

        view as usize
    });

    on_the_games_thread();

    result.unwrap_or_else(|_| {
        log_warn!("Bag accessor by id panicked.");
        NO_BAG
    })
}

extern "C" fn player_bag(owner: usize) -> usize {
    let Some(addresses) = addresses() else {
        return NO_BAG;
    };
    resolve(owner, addresses.played_character)
}

extern "C" fn partner_bag(owner: usize, _called_from: usize) -> usize {
    // While the box is showing it answers for the partner, for every caller.
    //
    // A caller filter was tried here — answer with the box only for the
    // inventory screen's own code, so questions asked out in the world stay
    // about the partner. It broke withdrawing: moving the selection into the
    // partner's half checks that half has something to select, through a call
    // site outside every range the filter knew, and with the partner's real
    // bag empty the selection refused to cross into a box full of items.
    //
    // Unconditional is also what the reference mod ships. The exposure is
    // small and bounded: the box lives for exactly one visit to the inventory
    // screen, so a world question can only be misanswered while the player is
    // standing in the menu with the box on screen.
    if crate::feature::item_box::is_open() {
        let view = crate::feature::item_box::view();
        if !view.is_null() {
            on_the_games_thread();
            return view as usize;
        }
    }

    let Some(addresses) = addresses() else {
        return NO_BAG;
    };

    if partner_unseen() {
        return games_own_bag(owner, addresses.partner_character);
    }

    let bag = resolve(owner, addresses.partner_character);
    note_partner(bag != NO_BAG);
    bag
}

// --- A partner the mod does not see, for testing ---

/// While set, questions about the partner's bag are answered with the game's
/// own bag and the store is never told.
///
/// This is what the store experiences while there is no partner in the party:
/// nothing asks it about that bag. The real thing needs a save from one
/// particular stretch of the game; this reproduces the store's side of it
/// anywhere, so a load, a wait, a save and a reload can be run against the
/// code that handles them. The partner carries on with the six slots the
/// game has, which is all they would have without the mod.
///
/// A debugging switch: `PartnerUnseen` in the configuration sets it at
/// startup and F6 flips it, both behind `Probe`.
static PARTNER_UNSEEN: AtomicBool = AtomicBool::new(false);

fn partner_unseen() -> bool {
    PARTNER_UNSEEN.load(Ordering::Relaxed)
}

pub fn set_partner_unseen(unseen: bool) {
    PARTNER_UNSEEN.store(unseen, Ordering::Relaxed);

    if unseen {
        log_info!(
            "Debug: the partner's bag is unseen. It is answered with the game's own six \
             slots and the store is not asked, as when no partner is in the party."
        );
    } else {
        log_info!("Debug: the partner's bag is seen again; the next question about it reaches the store.");
    }
}

pub fn toggle_partner_unseen() {
    set_partner_unseen(!partner_unseen());
}

/// The address the original accessor would have returned, and nothing else.
fn games_own_bag(owner: usize, character_getter: usize) -> usize {
    let result = std::panic::catch_unwind(|| {
        let Some(addresses) = addresses() else {
            return NO_BAG;
        };

        if owner == 0 || !owner.is_multiple_of(4) {
            return NO_BAG;
        }

        bag_offset(owner, character_getter, &addresses).map_or(NO_BAG, |offset| owner + offset)
    });

    result.unwrap_or(NO_BAG)
}

/// Whether the last answer about the partner's bag was a bag or nothing.
static PARTNER_ANSWER: AtomicU8 = AtomicU8::new(PARTNER_UNKNOWN);
/// Changes of that answer written to the log so far.
static PARTNER_CHANGES: AtomicUsize = AtomicUsize::new(0);

const PARTNER_UNKNOWN: u8 = 0;
const PARTNER_HERE: u8 = 1;
const PARTNER_GONE: u8 = 2;

/// Says in the log when the partner's bag starts or stops being answerable.
///
/// The original at `0x004DCA00` answers null whenever the holder has no
/// partner character (`[holder+0x3C]` is zero), and so does this. While that
/// lasts nothing asks about the partner's store, which is what every report
/// of a partner coming back with six slots had in common. These lines put
/// the moment the two part and the moment they meet into the log, next to
/// whatever the saves and loads in between did.
fn note_partner(answered: bool) {
    let now = if answered { PARTNER_HERE } else { PARTNER_GONE };

    if PARTNER_ANSWER.swap(now, Ordering::Relaxed) == now {
        return;
    }

    // A handful per session in play; the cap is for a caller that flickers.
    if PARTNER_CHANGES.fetch_add(1, Ordering::Relaxed) >= 64 {
        return;
    }

    // This runs inside the game's call, outside the guard `resolve` has of
    // its own. Writing a log line is not expected to panic, and must not be
    // allowed to unwind into the game if it ever does.
    let _ = std::panic::catch_unwind(|| {
        if answered {
            log_info!("The partner's bag is being answered for: a partner is in the party.");
        } else {
            log_info!("No partner in the party: the partner's bag answers nothing until one is.");
        }
    });
}

/// What waits for a moment on the game's own thread with no lock held.
///
/// An accessor is that moment while the inventory is up: the game calls one
/// at least once per drawn frame, and by the end of it the store's lock has
/// been released. The redraw a scroll on the polling thread calls for happens
/// here; doing it from the polling thread would be touching the game's objects
/// while the game is using them. Out of the inventory the moment is
/// `hook::frame`'s.
fn on_the_games_thread() {
    // Safety: accessors are only reached through the detours over the game's
    // own functions, so this is the game's thread, and both callees check
    // what they were given before acting on it.
    unsafe {
        crate::hook::panel::redraw_if_needed();
        crate::hook::panel::tick_lines();
    }
    crate::hook::frame::stand_in();
}

/// Works out which bag was asked for, and answers with this mod's view of it.
///
/// `character_getter` is the game function that names the character in
/// question; everything else is identical between the two accessors.
fn resolve(owner: usize, character_getter: usize) -> usize {
    let result = std::panic::catch_unwind(|| {
        let Some(addresses) = addresses() else {
            return NO_BAG;
        };

        if owner == 0 || !owner.is_multiple_of(4) {
            return NO_BAG;
        }

        let Some(offset) = bag_offset(owner, character_getter, &addresses) else {
            // Unknown character. The original answers null here, and so must
            // this: the caller checks for it.
            return NO_BAG;
        };

        // Safety: the game was about to return this address itself.
        let view = unsafe { registry::view_for(owner, offset) };

        if view.is_null() {
            // No store available. Fall back on the game's own bag, which leaves
            // that call unmodded rather than broken.
            if should_log() {
                log_debug!("No store for 0x{owner:08X}+0x{offset:02X}; using the game's bag.");
            }
            return owner + offset;
        }

        view as usize
    });

    // The lock the store needs is released by now, and this runs on the game's
    // own thread mid-frame, which is the only safe place to ask for a redraw.
    on_the_games_thread();

    // A panic must not unwind into the game. Null is what the original returns
    // for an unknown character, and every caller already handles it.
    result.unwrap_or_else(|_| {
        log_warn!("Bag accessor panicked.");
        NO_BAG
    })
}

/// Asks the game which character this is, and maps that to a bag offset.
fn bag_offset(owner: usize, character_getter: usize, addresses: &Addresses) -> Option<usize> {
    // Safety: the global is written by the game and read the same way here as
    // in the code being replaced.
    let holder = unsafe { (addresses.character_holder as *const usize).read_volatile() };
    if holder == 0 {
        return None;
    }

    let character = unsafe { thiscall0(character_getter, holder) };
    if character == 0 {
        return None;
    }

    let id = unsafe { thiscall0(addresses.character_id, character) } as i32;

    let offset = offset_for_id(id);
    if offset.is_none() && should_log() {
        log_debug!("Unrecognised character id {id} for owner 0x{owner:08X}.");
    }

    offset
}

/// Fallback lines logged before going quiet.
///
/// Both fallbacks sit on the per-frame accessor path, and a log line is a
/// synchronous file write under the log's lock. Enough to show up, then
/// silence, like every other per-frame site in the mod.
const LOG_LIMIT: usize = 8;

static FALLBACK_LOGS: AtomicUsize = AtomicUsize::new(0);

fn should_log() -> bool {
    FALLBACK_LOGS.fetch_add(1, Ordering::Relaxed) < LOG_LIMIT
}

/// Which of the two inline bags a character id refers to.
///
/// Straight from the originals, all of which compare against the same five ids
/// and answer with the same two offsets.
fn offset_for_id(id: i32) -> Option<usize> {
    if FIRST_BAG_IDS.contains(&id) {
        return Some(FIRST_BAG_OFFSET);
    }
    if SECOND_BAG_IDS.contains(&id) {
        return Some(SECOND_BAG_OFFSET);
    }
    None
}

/// The box's view, when this call asks about the other half.
///
/// "The other half" is any character that is not the one being played. Asking
/// which character that is costs two calls into the game and only happens while
/// the box is actually showing.
///
/// No caller filter, same as `partner_bag` and for the same reason: the checks
/// that let the selection cross into that half come from call sites no filter
/// managed to enumerate, and refusing them is what made the box read-only.
fn box_for(character_id: i32, _called_from: usize) -> Option<usize> {
    if !crate::feature::item_box::is_open() {
        return None;
    }

    if played_id()? == character_id {
        return None;
    }

    let view = crate::feature::item_box::view();
    (!view.is_null()).then_some(view as usize)
}

/// The id of the character currently being played.
fn played_id() -> Option<i32> {
    let addresses = addresses()?;

    // Safety: the global is written by the game and read the same way here as
    // in the code being replaced.
    let holder = unsafe { (addresses.character_holder as *const usize).read_volatile() };
    if holder == 0 {
        return None;
    }

    let character = unsafe { thiscall0(addresses.played_character, holder) };
    if character == 0 {
        return None;
    }

    Some(unsafe { thiscall0(addresses.character_id, character) } as i32)
}

/// The view the game is handed for this character's bag, for hooks that are
/// given a character id where the accessors are given the owner.
///
/// The owner is read from the global the game itself reads before calling
/// the by-id accessor (`mov ecx, [0xDCBF44]` at `0x005AF2C0`).
pub fn view_of_character(character_id: i32) -> Option<*mut crate::game::inventory::Bag> {
    let addresses = addresses()?;
    let owner = crate::debug::memory::read_i32(addresses.bag_owner_holder)? as u32 as usize;
    view_of_character_in(owner, character_id)
}

/// The same, for a routine that was handed the owner itself.
pub fn view_of_character_in(owner: usize, character_id: i32) -> Option<*mut crate::game::inventory::Bag> {
    let offset = offset_for_id(character_id)?;

    if owner == 0 || !owner.is_multiple_of(4) {
        return None;
    }

    // Safety: the same owner and offset the by-id accessor would be asked for.
    let view = unsafe { registry::view_for(owner, offset) };
    (!view.is_null()).then_some(view)
}

/// Where the played character's own bag is in the game's memory, which is
/// how the registry tells one store from another.
pub fn played_bag_address() -> Option<usize> {
    let addresses = addresses()?;
    let offset = played_offset()?;

    let owner = crate::debug::memory::read_i32(addresses.bag_owner_holder)? as u32 as usize;
    (owner != 0).then_some(owner + offset)
}

/// The view the game is handed for the partner's bag, or `None` when there
/// is no partner. Calls into the game, so only from the game's own thread.
pub fn view_of_partner() -> Option<*mut crate::game::inventory::Bag> {
    view_of(addresses()?.partner_character)
}

/// The same for the character being played.
#[cfg(any(feature = "expanded", feature = "itembox", feature = "saveanywhere"))]
pub fn view_of_played() -> Option<*mut crate::game::inventory::Bag> {
    view_of(addresses()?.played_character)
}

fn view_of(character_getter: usize) -> Option<*mut crate::game::inventory::Bag> {
    let addresses = addresses()?;

    let owner = crate::debug::memory::read_i32(addresses.bag_owner_holder)? as u32 as usize;
    if owner == 0 || !owner.is_multiple_of(4) {
        return None;
    }

    let offset = bag_offset(owner, character_getter, &addresses)?;

    // Safety: the same owner and offset the accessor itself would answer with.
    let view = unsafe { registry::view_for(owner, offset) };
    (!view.is_null()).then_some(view)
}

/// Whether the game would count this character's items at all.
///
/// `0x005AF2C0` answers zero when the word at `+0x1030` of the character is
/// not positive (`0x00522DF0` is `mov eax, [ecx+0x1030]`): the played
/// character when the id is theirs, the partner otherwise. `None` when that
/// character cannot be reached.
///
/// Calls into the game, so only from the game's own thread.
pub fn character_counts(character_id: i32) -> Option<bool> {
    const OFFSET_COUNTED_WHILE_POSITIVE: usize = 0x1030;

    let addresses = addresses()?;

    // Safety: the global is written by the game and read the same way here as
    // in the routine being mirrored.
    let holder = unsafe { (addresses.character_holder as *const usize).read_volatile() };
    if holder == 0 {
        return None;
    }

    let getter = if played_id()? == character_id {
        addresses.played_character
    } else {
        addresses.partner_character
    };

    let character = unsafe { thiscall0(getter, holder) };
    if character == 0 {
        return None;
    }

    crate::debug::memory::read_i32(character + OFFSET_COUNTED_WHILE_POSITIVE).map(|value| value > 0)
}

/// The object the two bags live in right now, read from the game's global.
/// Zero when the game has none; `None` when the addresses are not known, or
/// the global cannot be read.
pub fn current_owner() -> Option<usize> {
    let holder = addresses()?.bag_owner_holder;
    crate::debug::memory::read_i32(holder).map(|owner| owner as u32 as usize)
}

/// The bag offset of the character being played, for code that has to know
/// which of the two stores the screen's own selection is over.
pub fn played_offset() -> Option<usize> {
    #[cfg(test)]
    if let offset @ 1.. = PLAYED_IN_TESTS.load(std::sync::atomic::Ordering::Relaxed) {
        return Some(offset);
    }

    offset_for_id(played_id()?)
}

/// Whose turn it is where there is no game to ask, or zero. For tests that
/// hold the registry's `serial` turn, which put it back.
#[cfg(test)]
pub(crate) static PLAYED_IN_TESTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// The bag offset of the character not being played: the other of the two.
pub fn partner_offset() -> Option<usize> {
    played_offset().map(|played| {
        if played == FIRST_BAG_OFFSET {
            SECOND_BAG_OFFSET
        } else {
            FIRST_BAG_OFFSET
        }
    })
}

/// The global holding the inventory manager, from the address table.
pub fn inventory_holder() -> Option<usize> {
    let holder = addresses()?.inventory_holder;
    (holder != 0).then_some(holder)
}

/// Whether this call is the inventory screen asking.
///
/// Most of the screen lives in one stretch: its state machine at `0x005E1D10`,
/// the panel drawing at `0x005E7240`, and the setup below both.
///
/// The exception is the one that mattered. Moving an item from one half of the
/// screen to the other is done by a helper at `0x004DDFC0`, which fetches both
/// bags itself and so asks from its own address, nowhere near the rest of the
/// menu. Left out, every deposit went to the partner's real inventory — or,
/// with no partner in the room, the accessor answered null and the helper's
/// `test edi, edi` turned the whole swap into nothing at all.
///
/// Including it is safe: it has exactly one caller, `0x005E43F3`, and that is
/// the exchange handler inside the screen.
pub fn is_menu_code(address: usize) -> bool {
    const MENU_CODE: std::ops::Range<usize> = 0x005D_0000..0x005F_0000;
    const SWAP_HELPER: std::ops::Range<usize> = 0x004D_DFC0..0x004D_E0B8;

    MENU_CODE.contains(&address) || SWAP_HELPER.contains(&address)
}
