//! Answering "is this item in the bag" for slots the game cannot see.
//!
//! # The bug this exists for
//!
//! Standing at a typewriter with an ink ribbon in slot 9 of twelve, the game
//! said there was no ribbon. Scrolling the panel until the ribbon was one of the
//! six visible slots made the option to save appear.
//!
//! That is the cost of the whole design, arriving on schedule. The game is
//! handed a six-slot bag and walks it; anything the window is not showing does
//! not exist as far as it is concerned. It applies to keys, to ammunition, to
//! every question the game asks about what the player is carrying.
//!
//! # Why one hook is enough
//!
//! Every such question funnels through `Bag::find_item(id)`. It dispatches to
//! two narrower searches, and both of those have exactly one caller: this
//! function. So this is the single place where an item can be missed.
//!
//! # How it answers
//!
//! By moving the window and asking the game again, one position at a time,
//! until the game itself says yes. What counts as a match covers item types,
//! the personal slot and a handful of special ids, and none of that is
//! reimplemented here — the game remains the judge of its own question.
//!
//! # Where the window is left
//!
//! The answer is a slot number, and it only means something with the window
//! where the item is visible. Outside the screen one caller uses it: the
//! routine that takes an item away (`0x004DB910`), and for that one the window
//! stays on the item.
//!
//! The other nine compare the answer with -1 and are done, and for them the
//! window goes back at once. Two of those ask on every frame: while a
//! character holds a shaft key in its lock, and in room 12 of the train with
//! the ice pick in the bag. Leaving the window on the item had it going there
//! and back sixty times a second, with the weapon in hand out of view for most
//! of each frame.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info};
use crate::game::inventory::Bag;
use crate::store::registry::{self, Rest};

/// What the game returns when the item is not in the bag.
const NOT_FOUND: i32 = -1;

/// Searches logged before going quiet.
const LOG_LIMIT: usize = 12;

/// Where the trampoline rejoins the original, filled in at install time.
static CONTINUE: AtomicUsize = AtomicUsize::new(0);

/// Where the one call whose answer is used as a slot number returns to, filled
/// in at install time.
static SLOT_USER: AtomicUsize = AtomicUsize::new(0);

static SWEEPS: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Relaxed);
}

pub fn set_slot_user(address: usize) {
    SLOT_USER.store(address, Ordering::Relaxed);
}

/// Where the window is to be left for whoever asked.
fn rest_for(called_from: usize) -> Rest {
    if called_from == SLOT_USER.load(Ordering::Relaxed) {
        Rest::OnTheFind
    } else {
        Rest::WhereItWas
    }
}

/// Entry stub for `Bag::find_item`.
///
/// # Safety
/// Reached only through the detour over the original, so `ecx` holds the bag
/// and the item id is the single stack argument, which the callee removes.
#[unsafe(naked)]
pub unsafe extern "C" fn find_item_stub() {
    core::arch::naked_asm!(
        // Arguments in reverse: the return address, the id, then the bag.
        // Nothing has been pushed yet, so the id is at [esp+4] and the return
        // address at [esp]; each push shifts what follows.
        "push dword ptr [esp]",
        "push dword ptr [esp + 8]",
        "push ecx",
        "call {handler}",
        "add esp, 12",
        // __thiscall with one stack argument: the callee cleans it.
        "ret 4",
        handler = sym find_item,
    )
}

/// Calls the original, which the detour has jumped over the front of.
///
/// The first three instructions of the original are re-executed here and then
/// control joins it at the fourth, which is what the detour displaced. The
/// original ends in `ret 4`, so it removes the id pushed below.
///
/// # Safety
/// `CONTINUE` must hold the address of the fourth instruction, and the code
/// there must still be the original's.
#[unsafe(naked)]
unsafe extern "C" fn original(_bag: usize, _item_id: i32) -> i32 {
    core::arch::naked_asm!(
        "push ebp",
        "mov ebp, esp",
        // The object pointer belongs in ecx, and the id on the stack under the
        // return address the call below pushes.
        "mov ecx, [ebp + 8]",
        "push dword ptr [ebp + 12]",
        "call 2f",
        "mov esp, ebp",
        "pop ebp",
        "ret",
        // The three instructions the detour overwrote.
        "2:",
        "sub esp, 8",
        "push esi",
        "push edi",
        "jmp dword ptr [{continue_at}]",
        continue_at = sym CONTINUE,
    )
}

extern "C" fn find_item(bag: usize, item_id: i32, called_from: usize) -> i32 {
    let result = std::panic::catch_unwind(|| {
        if bag == 0 || !bag.is_multiple_of(4) {
            return NOT_FOUND;
        }

        let ask = || unsafe { original(bag, item_id) };

        // The overwhelming majority of searches are for something in view, and
        // those cost one call and nothing else.
        let found = ask();
        if found != NOT_FOUND {
            return found;
        }

        // Never sweep for the inventory screen. The screen asks about many
        // items every frame, and a sweep leaves the window wherever the answer
        // was found — which parked the box on its last six slots and made the
        // player's panel crawl through the store while it was being looked at.
        //
        // Outside the screen nothing is drawn, so moving the window is not
        // seen, and it is the only way to answer honestly.
        if crate::hook::accessor::is_menu_code(called_from) {
            return NOT_FOUND;
        }

        sweep(bag as *mut Bag, item_id, rest_for(called_from), ask)
    });

    result.unwrap_or(NOT_FOUND)
}

/// Looks through the rest of the store by showing it to the game.
fn sweep(bag: *mut Bag, item_id: i32, rest: Rest, mut ask: impl FnMut() -> i32) -> i32 {
    // The box is storage of the same kind and is searched the same way, but it
    // lives outside the registry, so it has to be offered the sweep too.
    let found = registry::probe_positions(bag, rest, &mut ask)
        .or_else(|| crate::feature::item_box::probe_positions(bag, rest, &mut ask));

    let Some(found) = found else {
        // Either the bag is not one of ours, in which case the first answer was
        // the whole truth, or the item really is not there.
        return NOT_FOUND;
    };

    if rest == Rest::WhereItWas {
        // Nothing moved, and it may be asked again on the very next frame.
        return found;
    }

    let seen = SWEEPS.fetch_add(1, Ordering::Relaxed);
    if seen < LOG_LIMIT {
        log_info!("Item {item_id} was out of view; the panel moved to slot {found}.");
    } else if seen == LOG_LIMIT {
        log_debug!("Out-of-view searches: logged {LOG_LIMIT}, staying quiet from here.");
    }

    // Only worth asking for when there is something on screen to correct. A
    // standing request is honoured on the next accessor call, and after a save
    // is loaded that call can land on a menu object the game has already freed.
    if crate::hook::panel::is_open() {
        crate::hook::panel::request_redraw();
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::addresses::for_build;
    use crate::game::build::{Build, SUPPORTED};

    /// Every call of the game's search outside the screen, by where it returns
    /// to, and whether what follows uses the slot. Read off the binary; there
    /// are no others, by address or through a table.
    #[test]
    fn the_window_stays_on_the_item_only_for_who_reaches_for_it() {
        const TAKES_IT_AWAY: usize = 0x004D_B958;
        const ONLY_ASK: [usize; 9] = [
            0x004F_33FB, 0x004F_3440, 0x0050_60B4, 0x0050_60FC, 0x0056_4BD4, 0x0057_9418, 0x0057_AD38, 0x0060_BAFE,
            0x0060_F1BE,
        ];
        let addresses = for_build(&Build { stamp: SUPPORTED.to_string() }).unwrap();
        set_slot_user(addresses.find_item_slot_user);

        assert_eq!(rest_for(TAKES_IT_AWAY), Rest::OnTheFind);
        for caller in ONLY_ASK {
            assert_eq!(rest_for(caller), Rest::WhereItWas, "0x{caller:08X}");
        }
    }
}
