//! Letting a pickup join a stack the game cannot see.
//!
//! # The bug this exists for
//!
//! Picking up handgun rounds with the handgun rounds on the other page made a
//! second pile instead of topping up the first. In the Leech Hunter mode,
//! where the whole game is collecting stacking charms, that filled the
//! inventory with half-piles.
//!
//! # Where the game decides
//!
//! `Bag::add_item` (`0x004DB4C0`) asks its slot-finding helper (`0x004DAFB0`)
//! where a single item goes. The helper first asks `0x004DBC70` whether the
//! piles of that item already in the bag have room for the whole amount:
//!
//! ```asm
//! 0x004DB09F  push dword ptr [esp+0x18]   ; count
//! 0x004DB0A3  push esi                    ; item id
//! 0x004DB0A4  call 0x004DBC70
//! 0x004DB0A9  test al, al
//! 0x004DB0AB  je   short 0x004DB0BA       ; no: fall back to first_empty
//! 0x004DB0AE  mov  eax, 0xA               ; yes: "merge"
//! ```
//!
//! and on `0xA`, `add_item` calls `0x004DC070` to pour the amount into them.
//! Both walk the six slots of the bag they were handed, and that is the whole
//! of the problem: a pile under the window is found, a pile anywhere else in
//! the store is not, and the helper goes on to `first_empty`.
//!
//! `0x004DBC70` has exactly one caller, the helper, and the helper is only
//! reached from `add_item` and from the pickup screen just before it calls
//! `add_item` itself (`0x005E12BD`, a one-shot state change). Neither holds a
//! slot number across the call, which is what makes moving the window here
//! safe — the same reasoning that lets `first_empty` move it for this helper.
//!
//! # How it answers
//!
//! The way `find_item` does: the window is shown at each position in turn and
//! the game's own check is asked again, until it says yes. It is then left
//! there, because the merge that follows walks the same six slots.
//!
//! The check needs the piles in view to hold the whole amount between them.
//! Room split across two pages is not found, and the pickup makes a new pile
//! as before; that is the game's own rule applied to what one window shows.
//!
//! # When nothing moves
//!
//! Two cases answer from the six in view alone, exactly as before this hook:
//!
//! - The store holds no pile of the item outside the window. Most pickups are
//!   of things that do not pile at all, and sweeping the store for a key
//!   would republish the view at every position to learn nothing.
//! - The inventory screen is in one of its interactive phases. Items are
//!   added from there too — a combination's result, an unloaded magazine —
//!   by code that has slot numbers of its own in hand, and the panel is on
//!   screen being read. `find_item` declines to sweep for the screen for the
//!   same reason. The pickup prompt is a different state machine and is not
//!   one of those phases.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info};
use crate::game::inventory::Bag;
use crate::store::registry;
use crate::store::window::Window;

/// Merges logged before going quiet.
const LOG_LIMIT: usize = 12;

/// Where the trampoline rejoins the original, filled in at install time.
static CONTINUE: AtomicUsize = AtomicUsize::new(0);

static MOVES: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Relaxed);
}

/// Entry stub for the "is there room in the piles of this item" check.
///
/// # Safety
/// Reached only through the detour over the original, so `ecx` holds the bag
/// and the item id and the amount are the two stack arguments, which the
/// callee removes.
#[unsafe(naked)]
pub unsafe extern "C" fn can_stack_stub() {
    core::arch::naked_asm!(
        // On entry: [esp] return address, [esp+4] id, [esp+8] amount. Each
        // push moves everything four bytes further away, so the same offset
        // reads the amount first and then the id.
        "push dword ptr [esp + 8]",
        "push dword ptr [esp + 8]",
        "push ecx",
        "call {handler}",
        "add esp, 12",
        // __thiscall with two stack arguments: the callee cleans them.
        "ret 8",
        handler = sym can_stack,
    )
}

/// Calls the original, which the detour has jumped over the front of.
///
/// The three instructions the detour displaced are re-executed and control
/// joins the original at the fourth. It ends in `ret 8`, removing the two
/// arguments pushed below. The answer is in `al`; the rest of `eax` is
/// whatever the original left there.
///
/// # Safety
/// `CONTINUE` must hold the address of the fourth instruction, and the code
/// there must still be the original's.
#[unsafe(naked)]
unsafe extern "C" fn original(_bag: usize, _item_id: i32, _amount: i32) -> u32 {
    core::arch::naked_asm!(
        "push ebp",
        "mov ebp, esp",
        "mov ecx, [ebp + 8]",
        "push dword ptr [ebp + 16]",
        "push dword ptr [ebp + 12]",
        "call 2f",
        "mov esp, ebp",
        "pop ebp",
        "ret",
        // The three instructions the detour overwrote.
        "2:",
        "sub esp, 8",
        "push ebp",
        "push edi",
        "jmp dword ptr [{continue_at}]",
        continue_at = sym CONTINUE,
    )
}

extern "C" fn can_stack(bag: usize, item_id: i32, amount: i32) -> u32 {
    let result = std::panic::catch_unwind(|| {
        if bag == 0 || !bag.is_multiple_of(4) {
            return false;
        }

        // Only the low byte is the answer.
        let ask = || unsafe { original(bag, item_id, amount) } & 0xFF != 0;

        // The screen's own actions keep the six they are looking at.
        if crate::hook::panel::screen_holds_the_window() {
            return ask();
        }

        let moved = match seek_pile(bag as *mut Bag, item_id, ask) {
            Seek::InView => return true,
            Seek::Nowhere => return false,
            Seek::Moved => true,
        };

        let seen = MOVES.fetch_add(1, Ordering::Relaxed);
        if seen < LOG_LIMIT {
            log_info!("A pile of item {item_id} was out of view; the panel moved to it for {amount} more.");
        } else if seen == LOG_LIMIT {
            log_debug!("Out-of-view piles: logged {LOG_LIMIT}, staying quiet from here.");
        }

        // The pickup screen draws the panel while this runs; what it shows
        // has just changed underneath it.
        if crate::hook::panel::is_open() {
            crate::hook::panel::request_redraw();
        }

        moved
    });

    // "No room" is the conservative answer: the game goes on to look for an
    // empty slot, which is what it did before this hook existed.
    u32::from(result.unwrap_or(false))
}

/// Where a pile with room turned up.
#[derive(Debug, PartialEq, Eq)]
enum Seek {
    /// Under the window as it stood; nothing moved.
    InView,
    /// At another position, where the window now rests.
    Moved,
    /// Nowhere in the store; the window is back where it started.
    Nowhere,
}

/// Asks at the window's position, then at every other one.
///
/// `ask` is the game's own check, answering for the six slots the bag shows
/// at the moment it is called.
fn seek_pile(bag: *mut Bag, item_id: i32, mut ask: impl FnMut() -> bool) -> Seek {
    // Nearly every pickup either has its pile in view or has none at all.
    // The first costs one call; the second is settled without showing the
    // game anything.
    if ask() {
        return Seek::InView;
    }

    if !pile_out_of_view(bag, item_id) {
        return Seek::Nowhere;
    }

    // The sweep speaks slot numbers: zero or more is a find, negative is not.
    let mut as_slot = || if ask() { 0 } else { -1 };

    // The box is storage of the same kind, kept outside the registry.
    let found = registry::probe_positions(bag, &mut as_slot)
        .or_else(|| crate::feature::item_box::probe_positions(bag, &mut as_slot));

    match found {
        Some(_) => Seek::Moved,
        None => Seek::Nowhere,
    }
}

/// Whether the store behind `bag` holds this item in a slot the game cannot
/// see from where the window is. The game's check matches on the id alone
/// (`cmp [edi-4], ebp` at `0x004DBD06`), and so does this.
fn pile_out_of_view(bag: *const Bag, item_id: i32) -> bool {
    let holds = |window: &mut Window| {
        window
            .items_out_of_view()
            .iter()
            .any(|item| item.id == item_id)
    };

    registry::with_view(bag, holds)
        .or_else(|| crate::feature::item_box::with_window(bag, holds))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::Item;
    use crate::store::registry::tests::{fresh_owner, game_writes, serial, view_of, FIRST};

    const ROUNDS: i32 = 0x20;
    const PILE_LIMIT: i32 = 30;

    /// The game's check, as `0x004DBC70` reads: room across the piles of this
    /// item among the six slots of the bag, compared with the amount.
    fn game_check(view: *const Bag, item_id: i32, amount: i32) -> bool {
        let bag = unsafe { view.read_volatile() };
        let room: i32 = bag
            .items
            .iter()
            .filter(|item| item.id == item_id)
            .map(|item| PILE_LIMIT - item.count)
            .sum();
        room >= amount
    }

    /// Twelve slots with a pile of rounds in slot nine, the window at the top.
    fn pile_on_the_second_page() -> *mut Bag {
        let owner = fresh_owner();
        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);

        let view = view_of(owner, FIRST);
        registry::with_view(view, |window| {
            window.store_mut().set(8, Item { id: ROUNDS, count: 10 });
        });
        view
    }

    #[test]
    fn a_pile_out_of_view_is_found_and_left_in_view() {
        let _turn = serial();
        let view = pile_on_the_second_page();

        let seek = seek_pile(view, ROUNDS, || game_check(view, ROUNDS, 15));
        assert_eq!(seek, Seek::Moved);

        // The merge that follows walks the six in view, so the pile has to
        // be one of them now. The sweep stops at the first position showing
        // it: store slot 8 comes into view at position 4, as slot 4.
        assert_eq!(registry::with_view(view, |window| window.position()), Some(4));

        let bag = unsafe { view.read_volatile() };
        assert_eq!(bag.items[4], Item { id: ROUNDS, count: 10 });
        assert_eq!(bag.items.iter().filter(|item| item.id == ROUNDS).count(), 1);
    }

    /// A key, a weapon, the first box of rounds: nothing to join anywhere,
    /// so the game is asked once and shown nothing else.
    #[test]
    fn an_item_with_no_pile_elsewhere_is_not_swept_for() {
        let _turn = serial();
        let view = pile_on_the_second_page();
        let mut asked = 0;

        let seek = seek_pile(view, 0x21, || {
            asked += 1;
            false
        });

        assert_eq!(seek, Seek::Nowhere);
        assert_eq!(asked, 1);
        assert_eq!(registry::with_view(view, |window| window.position()), Some(0));
    }

    /// The pile is there and the sweep runs, at every position: one look in
    /// place, then four positions of a twelve-slot store.
    #[test]
    fn a_pile_without_room_is_looked_for_at_every_position() {
        let _turn = serial();
        let view = pile_on_the_second_page();
        let mut asked = 0;

        let seek = seek_pile(view, ROUNDS, || {
            asked += 1;
            false
        });

        assert_eq!(seek, Seek::Nowhere);
        assert_eq!(asked, 1 + 4);
        assert_eq!(registry::with_view(view, |window| window.position()), Some(0));
    }

    #[test]
    fn a_pile_in_view_moves_nothing() {
        let _turn = serial();
        let view = pile_on_the_second_page();

        registry::with_view(view, |window| {
            window.set_position(6);
        });

        assert_eq!(seek_pile(view, ROUNDS, || game_check(view, ROUNDS, 15)), Seek::InView);
        assert_eq!(registry::with_view(view, |window| window.position()), Some(6));
    }

    #[test]
    fn no_pile_with_room_leaves_the_window_where_it_was() {
        let _turn = serial();
        let view = pile_on_the_second_page();

        // Twenty-five more do not fit in a pile of ten with a limit of thirty.
        assert_eq!(seek_pile(view, ROUNDS, || game_check(view, ROUNDS, 25)), Seek::Nowhere);
        assert_eq!(registry::with_view(view, |window| window.position()), Some(0));
    }

    #[test]
    fn a_bag_that_is_not_ours_gets_the_first_answer_only() {
        let _turn = serial();
        let mut calls = 0;
        let stranger = Box::into_raw(Box::new([0u32; 16])) as *mut Bag;

        let seek = seek_pile(stranger, ROUNDS, || {
            calls += 1;
            false
        });

        assert_eq!(seek, Seek::Nowhere);
        assert_eq!(calls, 1);
    }
}
