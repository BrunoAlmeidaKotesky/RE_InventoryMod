//! Replacements for the game's `Bag` methods.
//!
//! # Calling convention
//!
//! These are C++ methods compiled by MSVC, so they are `__thiscall`: the object
//! pointer arrives in `ecx` rather than on the stack, and the callee cleans up
//! whatever stack arguments there are.
//!
//! Rust cannot declare `__thiscall` on stable, so each replacement is a pair: a
//! naked stub that matches the game's convention exactly and does nothing but
//! move `ecx` onto the stack, and an ordinary function that does the work.
//!
//! Getting this wrong does not fail loudly. It unbalances the caller's stack,
//! and the crash lands somewhere unrelated, long after the real mistake.
//!
//! # Answering for a store the game cannot see
//!
//! These methods answer questions about a six-slot bag, and the game acts on
//! the answers inside that bag. So a count may never promise more than one
//! window position can show, and an index may never name a slot the game
//! cannot address, however many slots the store behind it has.
//!
//! Sliding the window to reach the room is only safe for callers that hold no
//! other slot number across the call. `Bag::add_item` (`0x004DB4C0`) and its
//! helper are such callers, and they are recognised by their return addresses.
//! The combine code is not: it keeps its source slot across its `first_empty`
//! and adjusts a count there afterwards, so a window that moved underneath it
//! would make that adjustment land on some other item. Every caller that is
//! not known to be safe gets an answer about the six slots in view, and
//! nothing moves.
//!
//! `add_item` is also what makes the count matter. For a two-slot item it
//! checks `count_empty` against two, writes the item at `first_empty`, and has
//! `organize` lay the pair out, asserting every index it touches against six.
//! Told three with one slot in view, it placed the item in slot 5, reached for
//! slot 6, and the game's own assertion ended the process.
//!
//! The exchange handler is the other half of the callers. It swaps the two
//! slots the player chose and organizes both bags, each within its six, so
//! only the six in view count there: told about the room on another page, it
//! put a hunting gun in the last free slot of this one, and the same assertion
//! ended the process. When this page is what lacks the second slot, one of its
//! items is moved to another page first, never the one chosen, which the game
//! holds by number. The equipped slot it reads again (`0x004DE090`).
//!
//! What nobody asks about first is left to `hook::tidy`, on the way into
//! `organize` itself.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info, log_warn};
use crate::feature::item_box;
use crate::game::addresses::Addresses;
use crate::game::inventory::{is_two_slot, Bag, BAG_SIZE};
use crate::hook::panel;
use crate::store::registry;
use crate::store::window::Window;

/// Calls logged per replacement before it goes quiet.
///
/// These run from menu code and can fire every frame. Enough lines to prove the
/// hook is live and returning sane values, then silence.
const LOG_LIMIT: usize = 8;

/// What the game's own search returns when there is no empty slot.
const NO_EMPTY_SLOT: i32 = -1;

static COUNT_EMPTY_CALLS: AtomicUsize = AtomicUsize::new(0);
static FIRST_EMPTY_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Return addresses of the callers that may have the window moved for them.
/// Filled in at install time from the address table.
static TWO_SLOT_FIRST_EMPTY: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static SINGLE_FIRST_EMPTY: AtomicUsize = AtomicUsize::new(0);
static TWO_SLOT_COUNT_EMPTY: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Return addresses of the exchange handler's two questions: the bag of
/// whoever is played, then the partner's or the box.
static EXCHANGE_COUNT_EMPTY: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

pub fn set_callers(addresses: &Addresses) {
    for (slot, address) in TWO_SLOT_FIRST_EMPTY
        .iter()
        .zip(addresses.two_slot_first_empty_callers)
    {
        slot.store(address, Ordering::Relaxed);
    }

    SINGLE_FIRST_EMPTY.store(addresses.single_first_empty_caller, Ordering::Relaxed);

    for (slot, address) in TWO_SLOT_COUNT_EMPTY
        .iter()
        .zip(addresses.two_slot_count_empty_callers)
    {
        slot.store(address, Ordering::Relaxed);
    }

    for (slot, address) in EXCHANGE_COUNT_EMPTY
        .iter()
        .zip(addresses.exchange_count_empty_callers)
    {
        slot.store(address, Ordering::Relaxed);
    }
}

/// Who is asking for a slot, as far as the return address says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Request {
    /// `add_item` placing a two-slot item: the window may move, and the slot
    /// must have a free neighbour in view.
    TwoSlot,
    /// `add_item` placing a single item: the window may move.
    Single,
    /// Anyone else: they may be holding slot numbers, so nothing moves.
    Unknown,
}

fn classify(called_from: usize) -> Request {
    if called_from == 0 {
        return Request::Unknown;
    }

    if TWO_SLOT_FIRST_EMPTY
        .iter()
        .any(|caller| caller.load(Ordering::Relaxed) == called_from)
    {
        return Request::TwoSlot;
    }

    if SINGLE_FIRST_EMPTY.load(Ordering::Relaxed) == called_from {
        return Request::Single;
    }

    Request::Unknown
}

fn is_two_slot_count(called_from: usize) -> bool {
    called_from != 0
        && TWO_SLOT_COUNT_EMPTY
            .iter()
            .any(|caller| caller.load(Ordering::Relaxed) == called_from)
}

/// What an exchange is about to do to the bag it asks about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Swap {
    /// The slot in view that changes hands.
    slot: usize,
    /// The id in it, zero for an empty slot.
    gives: i32,
    /// The id that takes its place.
    receives: i32,
}

/// The exchange behind a question, if that is where it comes from. `ids` are
/// the items chosen on the two sides, as the handler holds them.
fn swap_asked_about(called_from: usize, ids: [i32; 2]) -> Option<Swap> {
    let side = EXCHANGE_COUNT_EMPTY
        .iter()
        .position(|caller| called_from != 0 && caller.load(Ordering::Relaxed) == called_from)?;

    let slot = if side == 0 { panel::cursor() } else { panel::partner_cursor() };

    Some(Swap {
        slot: usize::try_from(slot?).ok()?,
        gives: ids[side],
        receives: ids[1 - side],
    })
}

/// Logs the first few calls to a replacement, then stops.
fn should_log(calls: &AtomicUsize, name: &str) -> bool {
    let seen = calls.fetch_add(1, Ordering::Relaxed);

    if seen == LOG_LIMIT {
        log_debug!("{name}: logged {LOG_LIMIT} calls, staying quiet from here.");
    }

    seen < LOG_LIMIT
}

/// Checks the pointer the game put in `ecx` as far as is possible from here.
fn is_usable(bag: *const Bag) -> bool {
    // A misaligned or null pointer means we are not being called as a method at
    // all, which is worth knowing before dereferencing it.
    !bag.is_null() && (bag as usize).is_multiple_of(4)
}

/// Entry stub for the game's "how many empty slots" method.
///
/// # Safety
/// Only reachable through the detour installed over the game's function, which
/// guarantees the convention: `ecx` holds the bag, no stack arguments, and the
/// caller expects the result in `eax`. The return address tells the handler
/// who is asking, and `ebx` and `esi` are still the caller's: nothing between
/// its `call` and here has touched them.
#[unsafe(naked)]
pub unsafe extern "C" fn count_empty_stub() {
    core::arch::naked_asm!(
        "push esi",
        "push ebx",
        "push dword ptr [esp + 8]",
        "push ecx",
        "call {handler}",
        "add esp, 16",
        "ret",
        handler = sym count_empty,
    )
}

/// How many empty slots the character has, as far as the game may be told.
///
/// For `add_item` they are counted across the store, not just the six in view,
/// which is what makes a larger inventory real; but capped at what one window
/// position can show, because that is where the game will put whatever it was
/// promised room for, once `first_empty` has moved the window there. Nothing
/// moves the window for anyone else, so anyone else is told about the six.
///
/// `ebx` and `esi` are what the caller has in them, which only means anything
/// for the callers known to keep something there.
extern "C" fn count_empty(bag: *mut Bag, called_from: usize, ebx: i32, esi: i32) -> i32 {
    let result = std::panic::catch_unwind(|| unsafe {
        if !is_usable(bag) {
            log_warn!("count_empty called with an unusable pointer: {:?}", bag);
            return 0;
        }

        let for_pair = is_two_slot_count(called_from);
        let swap = swap_asked_about(called_from, [ebx, esi]);
        let count = |window: &mut Window| {
            if for_pair {
                make_room_for_pair(window);
                return promised_room(window) as i32;
            }
            if let Some(swap) = swap {
                make_room_to_swap(window, swap);
            }
            window.visible_empty_count() as i32
        };

        // The box keeps its storage outside the registry, so it has to be asked
        // separately. Without this a twenty-four slot box reports itself full
        // after six items, because six is all the game can see of it.
        let empty = registry::with_view(bag, count)
            .or_else(|| item_box::with_window(bag, count))
            .unwrap_or_else(|| visible_empty_count(&*bag));

        if should_log(&COUNT_EMPTY_CALLS, "count_empty") {
            log_info!(
                "count_empty(0x{:08X}) = {}  [{}]{}",
                bag as usize,
                empty,
                describe(&*bag),
                if for_pair { "  two-slot" } else { "" }
            );
        }

        empty
    });

    // A panic must not unwind into the game. Returning zero says "the bag is
    // full", which makes the game refuse to add an item: wrong, but harmless.
    result.unwrap_or_else(|_| {
        log_warn!("count_empty panicked.");
        0
    })
}

/// Entry stub for the game's "index of the first empty slot" method.
///
/// # Safety
/// Same contract as `count_empty_stub`.
#[unsafe(naked)]
pub unsafe extern "C" fn first_empty_stub() {
    core::arch::naked_asm!(
        "push dword ptr [esp]",
        "push ecx",
        "call {handler}",
        "add esp, 8",
        "ret",
        handler = sym first_empty,
    )
}

/// A slot the caller may write an item into, or `-1` if there is none.
///
/// The returned index is used directly as `bag->items[index]`, so it has to be
/// one of the six the game has. Which caller is asking decides how the slot is
/// chosen; see `seek_slot`.
extern "C" fn first_empty(bag: *mut Bag, called_from: usize) -> i32 {
    let result = std::panic::catch_unwind(|| unsafe {
        if !is_usable(bag) {
            log_warn!("first_empty called with an unusable pointer: {:?}", bag);
            return NO_EMPTY_SLOT;
        }

        let request = classify(called_from);
        let seek = |window: &mut Window| seek_slot(window, request);

        let found = registry::with_view(bag, seek)
            .or_else(|| item_box::with_window(bag, seek))
            .unwrap_or_else(|| visible_first_empty(&*bag));

        if should_log(&FIRST_EMPTY_CALLS, "first_empty") {
            log_info!(
                "first_empty(0x{:08X}) = {}  [{}]  {:?} from 0x{:08X}",
                bag as usize,
                found,
                describe(&*bag),
                request,
                called_from
            );
        }

        found
    });

    // "No empty slot" is the conservative answer: the game declines to add the
    // item rather than writing one somewhere it should not.
    result.unwrap_or_else(|_| {
        log_warn!("first_empty panicked.");
        NO_EMPTY_SLOT
    })
}

/// The empty slots the game may be promised: what one window position shows.
fn promised_room(window: &Window) -> usize {
    window.roomiest_position().1
}

/// Closes holes when they are what stops a two-slot item from fitting.
///
/// The game's `organize` packs the six slots it can see after every change,
/// and nothing packs the rest of the store, so a slot freed on one page stays
/// free until something is put in it. Two such holes on different pages are
/// two free slots that no window shows together, and the promise above would
/// refuse the item with room to spare. Packing is what the game would have
/// done to a six-slot bag; here it is done to the whole store, and only when
/// it changes the answer.
fn make_room_for_pair(window: &mut Window) {
    if promised_room(window) >= 2 || window.store().count_empty() < 2 {
        return;
    }

    window.compact();
    log_info!(
        "Packed the store to make room for a two-slot item: {} slot(s) free together now.",
        promised_room(window)
    );
}

/// Moves one item to another page when an exchange lacks nothing but a second
/// free slot on this one.
///
/// The game refuses if there is none besides the slot that changes hands, and
/// asks for it only when a two-slot item comes in for a single one or for
/// nothing. So this looks at the same thing, and only then moves anything.
fn make_room_to_swap(window: &mut Window, swap: Swap) {
    if !is_two_slot(swap.receives) || is_two_slot(swap.gives) {
        return;
    }

    let free = window.visible_empty_count();
    if free > usize::from(swap.gives == 0) {
        return;
    }

    if window.free_a_slot_in_view(Some(swap.slot)) {
        // In case the exchange is refused for some other reason: it draws
        // everything again only when it goes through.
        panel::request_redraw();
        log_info!(
            "Moved one item to another page: item {} needs two slots on this one.",
            swap.receives
        );
    }
}

/// The visible slot a caller may write into, moving the window if it may.
///
/// A single item goes to the first empty slot in view. When none is in view
/// but the store has room, the window jumps to it: the game's own answer,
/// extended past the six.
///
/// A two-slot item was just promised `promised_room` slots, and the game will
/// write it here and have `organize` fit the pair among the six in view. If
/// the slots in view already hold two, the window stays — moving it for
/// nothing would scroll the equipped weapon out of sight. Otherwise it moves
/// to the position the promise was counted at, and the answer is the first
/// empty slot there. Either way the slot must leave room for its second half;
/// an answer that does not is refused, whatever the count said a moment ago.
///
/// Anyone else gets what is in view and nothing moves.
fn seek_slot(window: &mut Window, request: Request) -> i32 {
    match request {
        Request::TwoSlot => {
            if window.visible_empty_count() < 2 {
                let (position, room) = window.roomiest_position();
                if room == 0 {
                    return NO_EMPTY_SLOT;
                }
                window.set_position(position);
            }

            match window.first_visible_empty() {
                Some(slot) if slot + 1 < BAG_SIZE => slot as i32,
                _ => NO_EMPTY_SLOT,
            }
        }
        Request::Single => {
            if let Some(slot) = window.first_visible_empty() {
                return slot as i32;
            }

            let Some(index) = window.store().first_empty() else {
                return NO_EMPTY_SLOT;
            };

            window.reveal(index);
            window
                .visible_slot(index)
                .map_or(NO_EMPTY_SLOT, |slot| slot as i32)
        }
        Request::Unknown => window
            .first_visible_empty()
            .map_or(NO_EMPTY_SLOT, |slot| slot as i32),
    }
}

/// What the game's own code would have answered, ignoring the store.
///
/// Used when the store is unavailable. Falling back to the bag keeps the game
/// correct-but-unmodded instead of feeding it an answer derived from something
/// we could not read.
fn visible_empty_count(bag: &Bag) -> i32 {
    bag.items.iter().filter(|item| item.is_empty()).count() as i32
}

fn visible_first_empty(bag: &Bag) -> i32 {
    bag.items
        .iter()
        .position(|item| item.is_empty())
        .map_or(NO_EMPTY_SLOT, |index| index as i32)
}

/// The bag's item ids, for the log.
fn describe(bag: &Bag) -> String {
    let mut text = String::with_capacity(BAG_SIZE * 4);

    for (i, item) in bag.items.iter().enumerate() {
        if i > 0 {
            text.push(' ');
        }
        text.push_str(&item.id.to_string());
    }

    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::Item;

    const HERB: i32 = 30;

    fn herb() -> Item {
        Item { id: HERB, count: 1 }
    }

    fn filled(indices: impl IntoIterator<Item = usize>) -> Window {
        let mut window = Window::new(12);
        for i in indices {
            window.store_mut().set(i, herb());
        }
        window
    }

    /// Nine items in twelve slots, window on slots 4..10: one empty slot in
    /// view, three in the store. The state that took the game down.
    fn nine_of_twelve() -> Window {
        let mut window = filled(0..9);
        window.set_position(4);
        window
    }

    #[test]
    fn the_room_promised_fits_in_one_window() {
        let window = nine_of_twelve();

        assert_eq!(window.store().count_empty(), 3);
        assert_eq!(promised_room(&window), 3);
        assert_eq!(promised_room(&filled(0..12)), 0);
    }

    /// The answer used to be slot 5, whose partner slot does not exist.
    #[test]
    fn a_two_slot_item_is_never_placed_against_the_edge() {
        let mut window = nine_of_twelve();

        let slot = seek_slot(&mut window, Request::TwoSlot);

        assert_eq!(window.position(), 6);
        assert_eq!(slot, 3);
        assert!((slot as usize) + 1 < BAG_SIZE);
    }

    #[test]
    fn a_two_slot_item_keeps_the_window_when_it_already_has_room() {
        // Two free in view at 0..6, three free at 6..12.
        let mut window = filled((0..4).chain(6..9));

        let slot = seek_slot(&mut window, Request::TwoSlot);

        assert_eq!(window.position(), 0);
        assert_eq!(slot, 4);
    }

    #[test]
    fn a_single_item_takes_the_first_empty_slot_in_view() {
        let mut window = nine_of_twelve();

        assert_eq!(seek_slot(&mut window, Request::Single), 5);
        assert_eq!(window.position(), 4);
    }

    #[test]
    fn a_single_item_with_nothing_free_in_view_brings_the_room_into_view() {
        let mut window = filled(0..BAG_SIZE);

        let slot = seek_slot(&mut window, Request::Single);

        assert!(slot >= 0 && (slot as usize) < BAG_SIZE);
        assert_eq!(window.store_index(slot as usize), Some(BAG_SIZE));
    }

    /// The combine code holds its source slot across this call. A window that
    /// moved would put its count adjustment on some other item.
    #[test]
    fn an_unknown_caller_never_has_the_window_moved() {
        let mut window = filled(0..BAG_SIZE);

        assert_eq!(seek_slot(&mut window, Request::Unknown), NO_EMPTY_SLOT);
        assert_eq!(window.position(), 0);

        let mut open = filled(0..3);
        assert_eq!(seek_slot(&mut open, Request::Unknown), 3);
    }

    #[test]
    fn a_full_store_has_no_slot_for_anything() {
        let mut window = filled(0..12);

        assert_eq!(seek_slot(&mut window, Request::TwoSlot), NO_EMPTY_SLOT);
        assert_eq!(seek_slot(&mut window, Request::Single), NO_EMPTY_SLOT);
        assert_eq!(seek_slot(&mut window, Request::Unknown), NO_EMPTY_SLOT);
    }

    /// One hole on each page: two free slots that no window shows together.
    #[test]
    fn holes_on_different_pages_are_packed_for_a_two_slot_item() {
        let mut window = filled((0..5).chain(6..11));

        assert_eq!(promised_room(&window), 1);

        make_room_for_pair(&mut window);

        assert_eq!(promised_room(&window), 2);
        assert_eq!(window.store().count_empty(), 2);
        assert_eq!(seek_slot(&mut window, Request::TwoSlot), 4);
    }

    #[test]
    fn packing_is_not_done_when_the_answer_would_not_change() {
        let mut window = filled((0..5).chain(6..12));
        let before = window.store().clone();

        make_room_for_pair(&mut window);

        assert_eq!(*window.store(), before);
    }

    // --- The exchange ---

    use crate::game::inventory::SLOT_TWO_FILLER;
    use crate::hook::panel::tests::FakeMenu;
    use crate::store::registry::tests::{fresh_owner, game_organizes, serial, view_of, FIRST, SECOND};

    const RIFLE: i32 = 5;

    /// Gives one of the two a store with these ids, a page to look at and a
    /// weapon in hand, by its place in the store.
    fn holds(owner: usize, offset: usize, ids: &[i32], position: usize, equipped: Option<usize>) {
        registry::with_view(view_of(owner, offset), |window| {
            for (index, &id) in ids.iter().enumerate() {
                window.store_mut().set(index, if id == 0 { Item::EMPTY } else { Item { id, count: 1 } });
            }
            window.set_position(position);
            window.adopt_equipped(equipped.map_or(-1, |index| index as i32 - position as i32));
        });
    }

    fn held(owner: usize, offset: usize) -> Vec<i32> {
        registry::with_view(view_of(owner, offset), |window| {
            window.store().as_slice().iter().map(|item| item.id).collect()
        })
        .unwrap()
    }

    /// The exchange handler from its two questions on (`0x005E41F7`), and the
    /// routine it calls to do it (`0x004DDFC0`): one side is refused if it is
    /// to get a two-slot item for a single one with nothing free besides the
    /// slot that changes hands; then the two slots are swapped and both bags
    /// organized. `false` is "there is no room".
    fn game_exchanges(owner: usize, slots: [usize; 2]) -> bool {
        const RETURNS: [usize; 2] = [0x005E_41FC, 0x005E_4209];
        for (slot, address) in EXCHANGE_COUNT_EMPTY.iter().zip(RETURNS) {
            slot.store(address, Ordering::Relaxed);
        }

        // The list is up all along, which is what keeps the six where they are.
        let mut menu = FakeMenu::new();
        menu.phase(panel::PHASE_PARTNER_HALF);
        menu.cursor(slots[0] as i32);
        menu.partner_cursor(slots[1] as i32);

        let bags = [view_of(owner, FIRST), view_of(owner, SECOND)];
        let chosen = |side: usize| unsafe { (*bags[side]).items[slots[side]] };
        let ids = [chosen(0).id, chosen(1).id];

        let mut free = [0, 1].map(|side: usize| count_empty(bags[side], RETURNS[side], ids[0], ids[1]));
        for side in [0, 1] {
            free[side] -= i32::from(ids[side] == 0);
        }

        let wide = ids.map(is_two_slot);
        if wide[0] != wide[1] && ((wide[0] && free[1] == 0) || (wide[1] && free[0] == 0)) {
            return false;
        }

        // Both bags are asked for again.
        let bags = [view_of(owner, FIRST), view_of(owner, SECOND)];
        unsafe {
            let items = [(*bags[0]).items[slots[0]], (*bags[1]).items[slots[1]]];
            (*bags[0]).items[slots[0]] = items[1];
            (*bags[1]).items[slots[1]] = items[0];
            for side in [0, 1] {
                if (*bags[side]).equipped_index == slots[side] as i32 {
                    (*bags[side]).equipped_index = -1;
                }
            }
        }
        game_organizes(bags[0]);
        game_organizes(bags[1]);
        true
    }

    /// The report: the game closes when the hunting rifle is put away. The
    /// page being looked at has one slot left and the next one is empty; the
    /// game was told about the empty page and laid the pair out in this one.
    #[test]
    fn a_two_slot_item_fits_in_a_page_that_is_full() {
        let _turn = serial();
        let owner = fresh_owner();
        holds(owner, FIRST, &[RIFLE, SLOT_TWO_FILLER, 30], 0, None);
        holds(owner, SECOND, &[31, 32, 33, 34, 35, 0], 0, None);

        assert!(game_exchanges(owner, [0, 5]));

        assert_eq!(held(owner, FIRST)[..6], [30, 0, 0, 0, 0, 0]);
        let there = held(owner, SECOND);
        assert_eq!(there[..6], [RIFLE, SLOT_TWO_FILLER, 31, 32, 33, 34]);
        assert_eq!(there.iter().filter(|&&id| id == 35).count(), 1, "{there:?}");
    }

    /// One free slot besides the chosen one is all it takes, and none is a
    /// refusal; either way nothing is moved for it.
    #[test]
    fn a_two_slot_item_is_refused_only_without_a_second_slot() {
        let _turn = serial();

        // Eleven singles and the slot chosen: nowhere for the second half.
        let owner = fresh_owner();
        let full = [31, 32, 33, 34, 35, 0, 36, 37, 38, 39, 40, 41];
        holds(owner, FIRST, &[RIFLE, SLOT_TWO_FILLER], 0, None);
        holds(owner, SECOND, &full, 0, None);
        assert!(!game_exchanges(owner, [0, 5]));
        assert_eq!(held(owner, SECOND), full);

        // The page has the room already.
        let owner = fresh_owner();
        holds(owner, FIRST, &[RIFLE, SLOT_TWO_FILLER], 0, None);
        holds(owner, SECOND, &[31, 32, 33, 34, 0, 0, 36], 0, None);
        assert!(game_exchanges(owner, [0, 5]));
        assert_eq!(held(owner, SECOND)[6..8], [36, 0]);
    }

    /// What one of the two has in hand, wherever that is in the store.
    fn in_hand(owner: usize, offset: usize) -> Option<i32> {
        registry::with_view(view_of(owner, offset), |window| {
            window.equipped().and_then(|index| window.store().get(index)).map(|item| item.id)
        })
        .unwrap()
    }

    /// The other way round: taking one out of the box with the page in hand
    /// full, and the weapon being held on that page.
    #[test]
    fn the_weapon_in_hand_stays_in_hand() {
        let _turn = serial();
        let owner = fresh_owner();
        holds(owner, FIRST, &[31, 32, 33, 34, 35, 3], 0, Some(5));
        holds(owner, SECOND, &[RIFLE, SLOT_TWO_FILLER], 0, None);

        assert!(game_exchanges(owner, [0, 0]));

        let here = held(owner, FIRST);
        assert!(here[..6].contains(&3) && here[..6].contains(&RIFLE), "{here:?}");
        assert_eq!(here.iter().filter(|&&id| id != 0).count(), 7, "{here:?}");
        assert_eq!(in_hand(owner, FIRST), Some(3));

        // With nothing but the weapon to move it is the weapon that moves.
        let owner = fresh_owner();
        let pairs = [6, SLOT_TWO_FILLER, 7, SLOT_TWO_FILLER];
        holds(owner, FIRST, &[pairs.as_slice(), &[3, 0]].concat(), 0, Some(4));
        holds(owner, SECOND, &[RIFLE, SLOT_TWO_FILLER], 0, None);
        assert!(game_exchanges(owner, [5, 0]));
        assert_eq!(held(owner, FIRST)[..8], [pairs.as_slice(), &[RIFLE, SLOT_TWO_FILLER, 3, 0]].concat());
        assert_eq!(in_hand(owner, FIRST), Some(3));
    }

    /// Two pages with nothing free, one item for another of the same size, and
    /// a page with just the slot it takes.
    #[test]
    fn nothing_else_moves_when_there_is_room_already() {
        let _turn = serial();
        let exchange = |first: &[i32], second: &[i32], slots: [usize; 2]| {
            let owner = fresh_owner();
            holds(owner, FIRST, first, 0, None);
            holds(owner, SECOND, second, 0, None);
            assert!(game_exchanges(owner, slots));
            (held(owner, FIRST)[..8].to_vec(), held(owner, SECOND)[..8].to_vec())
        };

        let (first, second) = exchange(&[40, 41, 42, 43, 44, 45], &[31, 32, 33, 34, 35, 36], [2, 4]);
        assert_eq!(first, [40, 41, 35, 43, 44, 45, 0, 0]);
        assert_eq!(second, [31, 32, 33, 34, 42, 36, 0, 0]);

        let (rifle, shotgun) = ([RIFLE, SLOT_TWO_FILLER], [6, SLOT_TWO_FILLER]);
        let (first, second) = exchange(
            &[rifle.as_slice(), &[40, 41, 42, 43]].concat(),
            &[shotgun.as_slice(), &[31, 32, 33, 34]].concat(),
            [0, 0],
        );
        assert_eq!(first, [shotgun.as_slice(), &[40, 41, 42, 43, 0, 0]].concat());
        assert_eq!(second, [rifle.as_slice(), &[31, 32, 33, 34, 0, 0]].concat());

        let (first, second) = exchange(&rifle, &[31, 32, 33, 34, 35, 0], [0, 2]);
        assert_eq!(first, [33, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(second, [rifle.as_slice(), &[31, 32, 34, 35, 0, 0]].concat());
    }

    /// Every shape two stores of twelve can take, more or less: the game is
    /// never told of room it cannot use, nothing is lost or made, it is only
    /// refused when there is no second slot to be had, and neither of the two
    /// puts down a weapon that was not exchanged.
    #[test]
    fn no_exchange_closes_the_game_or_loses_anything() {
        let _turn = serial();
        let mut seed = 0x2545_F491_u32;
        let mut next = |below: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % below
        };
        let (mut done, mut refused) = (0, 0);

        for round in 0..20_000 {
            let owner = fresh_owner();
            let mut slots = [0, 0];
            let mut before = Vec::new();
            let mut room = [false, false];
            let mut hands = [None, None];

            for (side, offset) in [FIRST, SECOND].into_iter().enumerate() {
                // Rows of a pair, of singles, or with holes, all ids distinct.
                let mut ids = Vec::new();
                for row in 0..6 {
                    let single = |column: i32| 30 + 12 * side as i32 + 2 * row + column;
                    ids.extend(match next(7) {
                        0 | 1 => [[RIFLE, 6][side], SLOT_TWO_FILLER],
                        2..=4 => [single(0), single(1)],
                        5 => [single(0), 0],
                        _ => [0, 0],
                    });
                }
                let position = 2 * next(4) as usize;
                let heads: Vec<usize> = (0..6).filter(|slot| ids[position + slot] != SLOT_TWO_FILLER).collect();
                slots[side] = heads[next(heads.len() as u32) as usize];
                let in_hand = position + heads[next(heads.len() as u32) as usize];
                let equipped = (ids[in_hand] != 0 && next(2) == 0).then_some(in_hand);
                holds(owner, offset, &ids, position, equipped);

                // What the side receiving a pair needs, counted by hand.
                let chosen = position + slots[side];
                let free = |range: std::ops::Range<usize>| {
                    range.filter(|&index| ids[index] == 0 && index != chosen).count()
                };
                let movable = (position..position + 6)
                    .any(|index| (30..SLOT_TWO_FILLER).contains(&ids[index]) && index != chosen);
                hands[side] = equipped.filter(|&index| index != chosen).map(|index| ids[index]);
                let in_view = free(position..position + 6);
                room[side] = in_view > 0 || (movable && free(0..12) > 0);
                before.extend(ids);
            }

            let ids = [0, 1].map(|side| before[12 * side + position_of(owner, side) + slots[side]]);
            let wide = ids.map(is_two_slot);
            let fits = wide[0] == wide[1] || if wide[0] { room[1] } else { room[0] };

            assert_eq!(game_exchanges(owner, slots), fits, "round {round}: {before:?} {slots:?}");
            if fits {
                done += 1;
                assert_eq!([FIRST, SECOND].map(|offset| in_hand(owner, offset)), hands, "round {round}");
            } else {
                refused += 1;
            }

            let mut after = held(owner, FIRST);
            after.extend(held(owner, SECOND));
            before.sort_unstable();
            after.sort_unstable();
            assert_eq!(after, before, "round {round}");
        }

        assert!(done > 1_000 && refused > 100, "{done} went through, {refused} refused");
    }

    fn position_of(owner: usize, side: usize) -> usize {
        registry::with_view(view_of(owner, [FIRST, SECOND][side]), |window| window.position()).unwrap()
    }

    /// Calls the stub the way the exchange handler does: the bag in `ecx`, an
    /// id in each of `ebx` and `esi`, which must come back unharmed.
    #[unsafe(naked)]
    unsafe extern "C" fn ask_through_the_stub(bag: *mut Bag, ebx: i32, esi: i32, after: *mut [i32; 2]) -> i32 {
        core::arch::naked_asm!(
            "push ebx",
            "push esi",
            "mov ecx, [esp + 12]",
            "mov ebx, [esp + 16]",
            "mov esi, [esp + 20]",
            "call {stub}",
            "mov ecx, [esp + 24]",
            "mov [ecx], ebx",
            "mov [ecx + 4], esi",
            "pop esi",
            "pop ebx",
            "ret",
            stub = sym count_empty_stub,
        )
    }

    #[test]
    fn the_stub_hands_over_what_the_exchange_holds() {
        let _turn = serial();
        let owner = fresh_owner();
        let mut menu = FakeMenu::new();
        menu.partner_cursor(5);
        holds(owner, SECOND, &[31, 32, 33, 34, 35, 0], 0, None);

        // The question is told apart by where it returns to: right after the
        // `call`, nineteen bytes in.
        let function = ask_through_the_stub as *const () as usize;
        assert_eq!(unsafe { *((function + 14) as *const u8) }, 0xE8);
        EXCHANGE_COUNT_EMPTY[1].store(function + 19, Ordering::Relaxed);

        let mut after = [0, 0];
        let answer = unsafe { ask_through_the_stub(view_of(owner, SECOND), RIFLE, 0, &mut after) };

        assert_eq!((answer, after), (2, [RIFLE, 0]));
        assert_eq!(held(owner, SECOND)[6], 35);
    }
}
