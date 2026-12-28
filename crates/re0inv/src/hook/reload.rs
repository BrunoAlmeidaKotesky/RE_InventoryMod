//! Reloading from ammunition the game cannot see.
//!
//! # The gap this closes
//!
//! Out in the world the window rests on the equipped weapon. Two routines
//! then look for that weapon's ammunition among the six slots of the bag they
//! were handed, and nowhere else:
//!
//! - `0x004DB1D0`, "is there ammunition for what is equipped": the weapon's id
//!   indexes a table (`mov ebx, [eax*4+0xCC6918]; add ebx, 0x1F` at
//!   `0x004DB200`), zero there meaning the weapon takes none, and the six
//!   slots are walked for that id with a count that is not zero
//!   (`0x004DB22D`, `0x004DB24B`). The answer is in `al`. Four callers in the
//!   player's own code, one of which asserts on a no.
//! - `0x004DB6B0`, the reload itself: the same lookup, the matching slots
//!   gathered and sorted by count, the weapon filled up to what `0x004DC880`
//!   says it holds, emptied slots cleared, and `organize` run over the six if
//!   one was.
//!
//! With twelve slots, rounds five rows away from the gun were not in the six,
//! and a reload was refused with the ammunition in the inventory.
//!
//! # How it answers
//!
//! The weapon has to stay in view, because both routines start from the
//! equipped *slot*. So the weapon's row is held where it is, the way the
//! inventory's two-item actions hold their first item, and the other two rows
//! slide over the rest of the store until they show the ammunition. The game's
//! own routine is then asked again and does its own work on those six.
//!
//! For the question, everything is put back afterwards: it was only a
//! question. For the reload the store is packed, as the game packs its six,
//! and the window goes back to the weapon.
//!
//! The reload's one caller (`0x0050595C`) does not read the answer.
//!
//! Of what they call (the assert `0x00401F50`, the capacity lookup
//! `0x004DC880`, and `organize` `0x004DA9D0`, which calls only lookups) this mod
//! hooks the last, in `hook::tidy`. It may want the store's lock, which is not
//! held while the game runs.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info};
use crate::game::inventory::{Bag, BAG_SIZE};
use crate::store::registry;
use crate::store::window::Window;

/// Added to the table's entry to give the ammunition's item id.
const AMMO_ID_BASE: i32 = 0x1F;
/// Item ids the table is indexed by. The game does not check; this does.
const ITEM_IDS: std::ops::Range<i32> = 0..0x100;

/// Finds logged before going quiet.
const LOG_LIMIT: usize = 12;

static AMMO_TABLE: AtomicUsize = AtomicUsize::new(0);
static HAS_AMMO_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static LOAD_AMMO_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static FOUND: AtomicUsize = AtomicUsize::new(0);

pub fn set_ammo_table(address: usize) {
    AMMO_TABLE.store(address, Ordering::Relaxed);
}

pub fn set_has_ammo_continue(address: usize) {
    HAS_AMMO_CONTINUE.store(address, Ordering::Relaxed);
}

pub fn set_load_ammo_continue(address: usize) {
    LOAD_AMMO_CONTINUE.store(address, Ordering::Relaxed);
}

/// Entry stub for "is there ammunition for the equipped weapon".
///
/// # Safety
/// Reached only through the detour over the original: `ecx` holds the bag,
/// there are no stack arguments, and the answer is expected in `al`.
#[unsafe(naked)]
pub unsafe extern "C" fn has_ammo_stub() {
    core::arch::naked_asm!(
        "push ecx",
        "call {handler}",
        "add esp, 4",
        "ret",
        handler = sym has_ammo,
    )
}

/// Calls the original question, which the detour has jumped over the front of.
///
/// # Safety
/// `HAS_AMMO_CONTINUE` must hold the address of the instruction after the
/// five displaced here, and the code there must still be the original's.
#[unsafe(naked)]
unsafe extern "C" fn original_has_ammo(_bag: usize) -> u32 {
    core::arch::naked_asm!(
        "mov ecx, [esp + 4]",
        "call 2f",
        "ret",
        // The five instructions the detour overwrote. The first is the
        // original making room for a local, which its own `pop ecx` removes.
        "2:",
        "push ecx",
        "push ebx",
        "push esi",
        "push edi",
        "mov edi, ecx",
        "jmp dword ptr [{continue_at}]",
        continue_at = sym HAS_AMMO_CONTINUE,
    )
}

extern "C" fn has_ammo(bag: usize) -> u32 {
    let result = std::panic::catch_unwind(|| {
        if bag == 0 || !bag.is_multiple_of(4) {
            return false;
        }

        // Only the low byte is the answer.
        let ask = || unsafe { original_has_ammo(bag) } & 0xFF != 0;
        answer(bag as *mut Bag, Purpose::Question, ask)
    });

    // "No" is what the game was told before this hook existed.
    u32::from(result.unwrap_or(false))
}

/// Entry stub for the reload itself.
///
/// # Safety
/// As `has_ammo_stub`: `ecx` holds the bag, no stack arguments, `al` answers.
#[unsafe(naked)]
pub unsafe extern "C" fn load_ammo_stub() {
    core::arch::naked_asm!(
        "push ecx",
        "call {handler}",
        "add esp, 4",
        "ret",
        handler = sym load_ammo,
    )
}

/// Calls the original reload, which the detour has jumped over the front of.
///
/// # Safety
/// `LOAD_AMMO_CONTINUE` must hold the address of the instruction after the
/// three displaced here, and the code there must still be the original's.
#[unsafe(naked)]
unsafe extern "C" fn original_load_ammo(_bag: usize) -> u32 {
    core::arch::naked_asm!(
        "mov ecx, [esp + 4]",
        "call 2f",
        "ret",
        // The three instructions the detour overwrote.
        "2:",
        "sub esp, 0x2C",
        "push ebx",
        "mov ebx, ecx",
        "jmp dword ptr [{continue_at}]",
        continue_at = sym LOAD_AMMO_CONTINUE,
    )
}

extern "C" fn load_ammo(bag: usize) -> u32 {
    let result = std::panic::catch_unwind(|| {
        if bag == 0 || !bag.is_multiple_of(4) {
            return false;
        }

        let ask = || unsafe { original_load_ammo(bag) } & 0xFF != 0;
        answer(bag as *mut Bag, Purpose::Reload, ask)
    });

    // Its one caller does not read the answer; "nothing loaded" is the
    // honest one if this failed.
    u32::from(result.unwrap_or(false))
}

/// What the game is about to do with the ammunition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    /// Only asking. The window goes back exactly where it was.
    Question,
    /// Loading the weapon. The game has changed the six it was shown, and
    /// may have emptied a slot among them.
    Reload,
}

/// Asks the game in place, and if it says no, again with the ammunition
/// brought next to the weapon.
fn answer(bag: *mut Bag, purpose: Purpose, mut ask: impl FnMut() -> bool) -> bool {
    if ask() {
        return true;
    }

    // The screen's own actions keep the six they are looking at.
    if crate::hook::panel::screen_holds_the_window() {
        return false;
    }

    let Some(ammo) = equipped_ammo(bag) else {
        return false;
    };

    bring_ammo(bag, ammo, purpose, ask)
}

/// The ammunition the equipped weapon of this bag takes, from the game's
/// table; `None` when nothing is equipped or the weapon takes none.
fn equipped_ammo(bag: *const Bag) -> Option<i32> {
    let table = AMMO_TABLE.load(Ordering::Relaxed);
    if table == 0 {
        return None;
    }

    let weapon = registry::with_view(bag, |window| {
        window.equipped().and_then(|index| window.store().get(index))
    })??;

    if !ITEM_IDS.contains(&weapon.id) {
        return None;
    }

    let entry = crate::debug::memory::read_i32(table + weapon.id as usize * 4)?;
    (entry != 0).then_some(entry + AMMO_ID_BASE)
}

/// Holds the weapon's row, slides the rest of the store past it, and asks at
/// each place that shows a pile of `ammo`. Returns the game's answer.
fn bring_ammo(bag: *mut Bag, ammo: i32, purpose: Purpose, mut ask: impl FnMut() -> bool) -> bool {
    let view = bag as *const Bag;

    // Under the lock: is there anything to bring, and if so hold the row.
    let plan = registry::with_view(view, |window| {
        if window.is_pinned() {
            return None;
        }

        let weapon_slot = window.equipped().and_then(|index| window.visible_slot(index))?;

        let out_of_view = window
            .items_out_of_view()
            .iter()
            .any(|item| item.id == ammo && item.count != 0);
        if !out_of_view {
            return None;
        }

        let started_at = window.position();
        window.pin_row(weapon_slot / 2);
        Some((started_at, window.positions().collect::<Vec<usize>>()))
    })
    .flatten();

    let Some((started_at, positions)) = plan else {
        return false;
    };

    let mut found = false;

    for position in positions {
        let shows_ammo = registry::with_view(view, |window| {
            window.set_position(position);
            shows(window, ammo)
        })
        .unwrap_or(false);

        // The lock is released: the game reads the six just published.
        if shows_ammo && ask() {
            found = true;
            break;
        }
    }

    registry::with_view(view, |window| match purpose {
        Purpose::Question => {
            window.unpin(None);
            window.set_position(started_at);
        }
        // The game packed the six it saw, which were not six neighbours:
        // a slot it emptied is now a hole in the middle of the store. Packed
        // here the way the game packs a bag, with the weapon found again
        // afterwards and brought back into view.
        Purpose::Reload if found => {
            window.compact();
            window.keep_equipped_visible();
        }
        Purpose::Reload => {
            window.unpin(None);
            window.set_position(started_at);
        }
    });

    if found {
        let seen = FOUND.fetch_add(1, Ordering::Relaxed);
        if seen < LOG_LIMIT {
            log_info!("Ammunition (item {ammo}) was out of view of the equipped weapon; found for {purpose:?}.");
        } else if seen == LOG_LIMIT {
            log_debug!("Out-of-view ammunition: logged {LOG_LIMIT}, staying quiet from here.");
        }
    }

    found
}

/// Whether one of the six in view is a pile of `ammo` with something in it.
fn shows(window: &Window, ammo: i32) -> bool {
    (0..BAG_SIZE)
        .filter_map(|slot| window.store_index(slot))
        .filter_map(|index| window.store().get(index))
        .any(|item| item.id == ammo && item.count != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::Item;
    use crate::store::registry::tests::{fresh_owner, game_writes, serial, view_of, FIRST};

    const HANDGUN: i32 = 4;
    const ROUNDS: i32 = 0x20;

    /// The game's question as `0x004DB1D0` reads: a pile of the ammunition,
    /// not empty, among the six, with something equipped among them too.
    fn game_has_ammo(view: *const Bag) -> bool {
        let bag = unsafe { view.read_volatile() };
        (0..BAG_SIZE as i32).contains(&bag.equipped_index)
            && bag.items.iter().any(|item| item.id == ROUNDS && item.count != 0)
    }

    /// Twelve slots: the handgun equipped in the first, rounds in the tenth,
    /// and the window on the weapon, as it is out in the world. The other
    /// five are one-slot items; ids 5 to 9 would be two-slot weapons.
    fn rounds_five_rows_from_the_gun() -> *mut Bag {
        let owner = fresh_owner();
        game_writes(owner, FIRST, &[HANDGUN, 2, 3, 0x30, 0x31, 0x32]);

        let view = view_of(owner, FIRST);
        unsafe { (*view).equipped_index = 0 };
        registry::with_view(view, |window| {
            window.store_mut().set(9, Item { id: ROUNDS, count: 15 });
        });
        view
    }

    #[test]
    fn ammunition_out_of_view_is_found_and_the_window_put_back() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();
        assert!(!game_has_ammo(view));

        assert!(bring_ammo(view, ROUNDS, Purpose::Question, || game_has_ammo(view)));

        let state = registry::with_view(view, |window| (window.position(), window.is_pinned(), window.equipped()));
        assert_eq!(state, Some((0, false, Some(0))));

        // The six are the ones the game had before it asked.
        let bag = unsafe { view.read_volatile() };
        assert_eq!(bag.items[0].id, HANDGUN);
        assert_eq!(bag.equipped_index, 0);
        assert!(bag.items.iter().all(|item| item.id != ROUNDS));
    }

    #[test]
    fn the_weapon_stays_in_view_while_the_game_is_asked() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();
        let mut seen_together = false;

        bring_ammo(view, ROUNDS, Purpose::Question, || {
            let bag = unsafe { view.read_volatile() };
            seen_together = bag.items[bag.equipped_index as usize].id == HANDGUN && game_has_ammo(view);
            seen_together
        });

        assert!(seen_together);
    }

    #[test]
    fn with_no_ammunition_anywhere_the_game_is_not_asked_again() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();
        registry::with_view(view, |window| {
            window.store_mut().set(9, Item::EMPTY);
        });
        let mut asked = 0;

        let found = bring_ammo(view, ROUNDS, Purpose::Question, || {
            asked += 1;
            false
        });

        assert!(!found);
        assert_eq!(asked, 0);
        assert_eq!(registry::with_view(view, |window| window.is_pinned()), Some(false));
    }

    /// An empty pile is not ammunition: the game's walk skips a count of zero.
    #[test]
    fn an_empty_pile_out_of_view_does_not_count() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();
        registry::with_view(view, |window| {
            window.store_mut().set(9, Item { id: ROUNDS, count: 0 });
        });

        assert!(!bring_ammo(view, ROUNDS, Purpose::Question, || game_has_ammo(view)));
    }

    /// The game's reload, reduced to what matters here: everything from the
    /// first pile of rounds among the six goes into the equipped weapon, and
    /// the emptied slot is cleared.
    fn game_reloads(view: *mut Bag) -> bool {
        let mut bag = unsafe { view.read_volatile() };
        let Ok(weapon) = usize::try_from(bag.equipped_index) else {
            return false;
        };
        let Some(pile) = bag.items.iter().position(|item| item.id == ROUNDS && item.count != 0) else {
            return false;
        };

        bag.items[weapon].count += bag.items[pile].count;
        bag.items[pile] = Item::EMPTY;
        unsafe { view.write_volatile(bag) };
        true
    }

    #[test]
    fn a_reload_takes_rounds_from_out_of_view_and_leaves_the_store_packed() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();

        assert!(bring_ammo(view, ROUNDS, Purpose::Reload, || game_reloads(view)));

        let (items, equipped, pinned) = registry::with_view(view, |window| {
            (window.store().as_slice().to_vec(), window.equipped(), window.is_pinned())
        })
        .unwrap();

        assert!(!pinned);
        assert!(items.iter().all(|item| item.id != ROUNDS), "{items:?}");
        assert_eq!(items[0], Item { id: HANDGUN, count: 1 + 15 });
        assert_eq!(equipped, Some(0));

        // Nothing else was lost, and no hole is left before an item.
        let ids: Vec<i32> = items.iter().map(|item| item.id).filter(|id| *id != 0).collect();
        assert_eq!(ids, [HANDGUN, 2, 3, 0x30, 0x31, 0x32]);
        let last = items.iter().rposition(|item| !item.is_empty()).unwrap();
        assert!(items[..=last].iter().all(|item| !item.is_empty()));

        // And the game is looking at the weapon again.
        let bag = unsafe { view.read_volatile() };
        assert_eq!(bag.items[bag.equipped_index as usize].id, HANDGUN);
    }

    #[test]
    fn a_reload_that_finds_nothing_leaves_everything_where_it_was() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();

        assert!(!bring_ammo(view, ROUNDS, Purpose::Reload, || false));

        let state = registry::with_view(view, |window| {
            (window.position(), window.is_pinned(), window.store().get(9))
        });
        assert_eq!(state, Some((0, false, Some(Item { id: ROUNDS, count: 15 }))));
    }

    #[test]
    fn nothing_equipped_brings_nothing() {
        let _turn = serial();
        let view = rounds_five_rows_from_the_gun();
        unsafe { (*view).equipped_index = -1 };

        assert!(!bring_ammo(view, ROUNDS, Purpose::Question, || game_has_ammo(view)));
        assert_eq!(registry::with_view(view, |window| window.position()), Some(0));
    }
}
