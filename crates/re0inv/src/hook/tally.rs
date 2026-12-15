//! Counting an item across the whole inventory, not the six in view.
//!
//! `0x005AF2C0` is `int __stdcall(character_id, item_id)`: how many of an item
//! a character carries. It fetches the character's bag through the by-id
//! accessor, and adds up the counts of every slot among the six whose id is
//! the one asked for (`cmp [edi-4], ebp` at `0x005AF3B8`, `add ebx, [edi]` at
//! `0x005AF3D6`). Before that it answers zero outright when the character's
//! word at `+0x1030` is not positive (`0x005AF35F`, through `0x00522DF0`):
//! the one being played if the id is theirs, the partner otherwise.
//!
//! Its two call sites, `0x005AF9E4` and `0x005AF9F5`, ask about items `0x5B`
//! for character 2 and `0x5A` for character 5 and keep the sum in a screen
//! object: a running total the game shows. With more than six slots, piles on
//! the other page were left out of it.
//!
//! The hook lets the game count what it can see, and adds what it cannot.
//! The game's own early zero is respected: the same word is read, and nothing
//! is added when the game would not have counted at all.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info};
use crate::game::inventory::Bag;
use crate::store::registry;

/// Additions logged before going quiet. This is asked every frame the total
/// is on screen.
const LOG_LIMIT: usize = 4;

static CONTINUE: AtomicUsize = AtomicUsize::new(0);
/// The global the displaced instruction reads, `mov ecx, [0xDCBF44]`.
static OWNER_HOLDER: AtomicUsize = AtomicUsize::new(0);
static ADDED: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Relaxed);
}

pub fn set_owner_holder(address: usize) {
    OWNER_HOLDER.store(address, Ordering::Relaxed);
}

/// Entry stub for the count.
///
/// # Safety
/// Reached only through the detour over the original: two stack arguments,
/// which the callee removes, and the sum expected in `eax`.
#[unsafe(naked)]
pub unsafe extern "C" fn count_item_stub() {
    core::arch::naked_asm!(
        // [esp] return address, [esp+4] character id, [esp+8] item id. Each
        // push moves both four bytes further away.
        "push dword ptr [esp + 8]",
        "push dword ptr [esp + 8]",
        "call {handler}",
        "add esp, 8",
        "ret 8",
        handler = sym count_item,
    )
}

/// Calls the original, which the detour has jumped over the front of.
///
/// # Safety
/// `CONTINUE` must hold the address of the instruction after the one
/// displaced, and `OWNER_HOLDER` the global that instruction read.
#[unsafe(naked)]
unsafe extern "C" fn original(_character_id: i32, _item_id: u32) -> i32 {
    core::arch::naked_asm!(
        "push dword ptr [esp + 8]",
        "push dword ptr [esp + 8]",
        // The original ends in `ret 8`, removing the two just pushed.
        "call 2f",
        "ret",
        "2:",
        // `mov ecx, [0xDCBF44]`, the one instruction the detour overwrote,
        // with the address taken from the table instead of written here.
        "mov ecx, dword ptr [{holder}]",
        "mov ecx, [ecx]",
        "jmp dword ptr [{continue_at}]",
        holder = sym OWNER_HOLDER,
        continue_at = sym CONTINUE,
    )
}

extern "C" fn count_item(character_id: i32, item_id: u32) -> i32 {
    // Safety: the arguments are the game's own, passed straight through.
    let seen = unsafe { original(character_id, item_id) };

    let result = std::panic::catch_unwind(|| {
        // The original reads the id as a word.
        let item_id = (item_id & 0xFFFF) as i32;

        // While the box is on screen the by-id accessor answers with the
        // box for whoever is not being played, so what the game just counted
        // may not be this character's bag at all. Its answer stands.
        if crate::feature::item_box::is_open() {
            return seen;
        }

        let Some(view) = crate::hook::accessor::view_of_character(character_id) else {
            return seen;
        };

        let unseen = out_of_view_total(view, item_id);
        if unseen == 0 {
            return seen;
        }

        // The game answers zero for a character whose `+0x1030` is not
        // positive, whatever they carry. Unknown counts as that: the six in
        // view are all the game ever counted.
        if crate::hook::accessor::character_counts(character_id) != Some(true) {
            return seen;
        }

        let logged = ADDED.fetch_add(1, Ordering::Relaxed);
        if logged < LOG_LIMIT {
            log_info!("Counting item {item_id} for character {character_id}: {seen} in view, {unseen} more out of it.");
        } else if logged == LOG_LIMIT {
            log_debug!("Out-of-view counts: logged {LOG_LIMIT}, staying quiet from here.");
        }

        seen.saturating_add(unseen)
    });

    result.unwrap_or(seen)
}

/// The counts of every pile of `item_id` the store holds outside the six the
/// game was shown. The game matches on the id alone, and so does this.
fn out_of_view_total(view: *const Bag, item_id: i32) -> i32 {
    registry::with_view(view, |window| {
        window
            .items_out_of_view()
            .iter()
            .filter(|item| item.id == item_id)
            .fold(0i32, |sum, item| sum.saturating_add(item.count))
    })
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::Item;
    use crate::store::registry::tests::{fresh_owner, game_writes, serial, view_of, FIRST};

    const CHARM: i32 = 0x5A;

    #[test]
    fn piles_on_the_other_page_are_added_and_piles_in_view_are_not() {
        let _turn = serial();
        let owner = fresh_owner();
        game_writes(owner, FIRST, &[CHARM, 2, 3, 0x30, 0x31, 0x32]);

        let view = view_of(owner, FIRST);
        registry::with_view(view, |window| {
            window.store_mut().set(7, Item { id: CHARM, count: 4 });
            window.store_mut().set(10, Item { id: CHARM, count: 9 });
            window.store_mut().set(11, Item { id: 0x33, count: 50 });
        });

        // The one in view is the game's to count.
        assert_eq!(out_of_view_total(view, CHARM), 13);

        // Scrolled so the two are in view and the first is not.
        registry::with_view(view, |window| {
            window.set_position(6);
        });
        assert_eq!(out_of_view_total(view, CHARM), 1);
    }

    #[test]
    fn a_bag_that_is_not_ours_adds_nothing() {
        let _turn = serial();
        let stranger = Box::into_raw(Box::new([0u32; 16])) as *const Bag;
        assert_eq!(out_of_view_total(stranger, CHARM), 0);
    }
}
