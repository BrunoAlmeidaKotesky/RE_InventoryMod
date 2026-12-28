//! Making sure of the room before the game tidies the six.
//!
//! After every change to a bag the game lays its six slots out again: the
//! two-slot items first, each with its filler, then the single ones, with no
//! hole between them (`0x004DA9D0`, "organize" in the notes). It asserts every
//! slot it writes against six and closes when they run out:
//!
//! ```asm
//! 0x004DADC1  cmp esi, 6            ; the next slot to be written
//! 0x004DADC4  jb  0x004DADDA
//!             ...                   ; "index < 6", and the end of the game
//! ```
//!
//! In a bag of six that cannot happen, because whoever puts something in it
//! has asked for room first and room is always among the same six. Behind a
//! window it can be on another page.
//!
//! The way in that was left after `hook::bag`: a grenade launcher on the
//! floor, "Use" on the question, and Combine with grenades in a page that is
//! full. The game writes the launcher over the grenades (`0x004DDE20`, or
//! `0x004DAF30` for an empty one that changes its ammunition), which is two
//! slots where there was one.
//!
//! So the rule is kept here, where all fifteen callers come through, and not
//! once more for one of them: if what is in the six does not fit in six, a
//! single item goes to another page first. No caller has a slot number left
//! to be wrong about afterwards, since the tidying moves everything anyway;
//! the one that wants to know where its item went (`0x004DB58D`) looks it up
//! in what the routine answers.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_info, log_warn};
use crate::feature::item_box;
use crate::game::inventory::{slots_taken, Bag, BAG_SIZE};
use crate::hook::panel;
use crate::store::registry;
use crate::store::window::Window;

/// `sub esp, 0x3C; push ebx; mov ebx, [esp+0x44]`: eight bytes, three whole
/// instructions, which the stub does itself.
pub const PROLOGUE: [u8; 8] = [0x83, 0xEC, 0x3C, 0x53, 0x8B, 0x5C, 0x24, 0x44];

/// The instruction after those.
static CONTINUE: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Relaxed);
}

/// On the way into the game's routine, which then runs as it is.
///
/// # Safety
/// Reached only through the detour over the original, a method with the bag in
/// `ecx` and one argument on the stack that it takes off itself. `eax` and
/// `edx` mean nothing on the way in; the rest is as the caller left it.
#[unsafe(naked)]
pub unsafe extern "C" fn organize_stub() {
    core::arch::naked_asm!(
        "push ecx",
        // The argument, which the handler is free to overwrite.
        "push ecx",
        "call {handler}",
        "add esp, 4",
        "pop ecx",
        // The three instructions the detour overwrote.
        "sub esp, 0x3C",
        "push ebx",
        "mov ebx, [esp + 0x44]",
        "jmp dword ptr [{continue_at}]",
        handler = sym about_to_tidy,
        continue_at = sym CONTINUE,
    )
}

extern "C" fn about_to_tidy(bag: *const Bag) {
    let result = std::panic::catch_unwind(|| {
        if bag.is_null() || !(bag as usize).is_multiple_of(4) {
            return;
        }

        // Looked at first, and nothing touched, because this is true of all
        // but one tidying in a great many.
        // Safety: the game is about to read the same six slots.
        let taken = slots_taken(unsafe { &(*bag).items });
        if taken <= BAG_SIZE {
            return;
        }

        let moved = registry::with_view(bag, make_it_fit)
            .or_else(|| item_box::with_window(bag, make_it_fit))
            .unwrap_or(0);

        if taken - moved > BAG_SIZE {
            log_warn!("The six in view need {taken} slots, and no more of it can go to another page.");
            return;
        }

        panel::request_redraw();
        log_info!("Moved {moved} item(s) to another page: these six need {taken} slots.");
    });

    if result.is_err() {
        log_warn!("Making room for the six in view panicked.");
    }
}

/// Moves single items out of view until the rest fit in it, and answers how
/// many it took.
fn make_it_fit(window: &mut Window) -> usize {
    let mut moved = 0;
    while window.slots_taken_in_view() > BAG_SIZE && window.free_a_slot_in_view(None) {
        moved += 1;
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::{Item, SLOT_TWO_FILLER as TAIL};
    use crate::store::registry::tests::{fresh_owner, game_organizes, serial, view_of, FIRST};

    const HANDGUN: i32 = 3;
    const LAUNCHER: i32 = 7;
    const GRENADES: i32 = 35;

    /// The routine has to begin as if it had been called itself: the bag in
    /// `ecx`, the caller's `ebx` on the stack and the argument in it, room for
    /// what it keeps there, and nothing else changed. It takes the argument
    /// off the stack on its way out, which the caller here depends on.
    #[test]
    fn the_routine_begins_as_if_it_had_been_called_itself() {
        /// The rest of the routine: says what it was handed, and leaves the
        /// way the original does (`0x004DAF26`).
        #[unsafe(naked)]
        unsafe extern "C" fn rest() {
            core::arch::naked_asm!(
                "mov [ebx], ecx",
                "mov [ebx + 4], esi",
                "mov [ebx + 8], edi",
                "mov [ebx + 12], ebp",
                "pop ebx",
                "add esp, 0x3C",
                "ret 4",
            )
        }

        #[unsafe(naked)]
        unsafe extern "C" fn call(_bag: *const Bag, _answer: *mut u32) {
            core::arch::naked_asm!(
                "push ebx",
                "push esi",
                "push edi",
                "push ebp",
                "mov ecx, [esp + 20]",
                "mov eax, [esp + 24]",
                "mov ebx, 0x11111111",
                "mov esi, 0x22222222",
                "mov edi, 0x33333333",
                "mov ebp, 0x44444444",
                "push eax",
                "call {stub}",
                "mov eax, [esp + 24]",
                "mov [eax + 16], ebx",
                "pop ebp",
                "pop edi",
                "pop esi",
                "pop ebx",
                "ret",
                stub = sym organize_stub,
            )
        }

        let before = CONTINUE.swap(rest as unsafe extern "C" fn() as usize, Ordering::SeqCst);
        let bag = Bag::from_bytes(&[0; 64]);
        let mut answer = [0; 5];
        unsafe { call(&bag, answer.as_mut_ptr()) };
        CONTINUE.store(before, Ordering::SeqCst);

        let bag = &raw const bag as u32;
        assert_eq!(answer, [bag, 0x2222_2222, 0x3333_3333, 0x4444_4444, 0x1111_1111]);
    }

    /// A store with these ids, looked at from `position`, and the bag the game
    /// has of it.
    fn holds(owner: usize, ids: &[i32], position: usize, equipped: i32) -> *mut Bag {
        registry::with_view(view_of(owner, FIRST), |window| {
            for (index, &id) in ids.iter().enumerate() {
                window.store_mut().set(index, if id == 0 { Item::EMPTY } else { Item { id, count: 1 } });
            }
            window.set_position(position);
            window.adopt_equipped(equipped);
        });
        view_of(owner, FIRST)
    }

    fn held(owner: usize) -> Vec<i32> {
        registry::with_view(view_of(owner, FIRST), |window| {
            window.store().as_slice().iter().map(|item| item.id).collect()
        })
        .unwrap()
    }

    fn write(view: *mut Bag, slot: usize, id: i32, count: i32) {
        unsafe { (*view).items[slot] = Item { id, count } };
    }

    fn in_hand(view: *mut Bag) -> Option<i32> {
        let bag = unsafe { &*view };
        usize::try_from(bag.equipped_index).ok().map(|slot| bag.items[slot].id)
    }

    /// The crash (`re0hd.exe.9564.dmp`): a grenade launcher on the floor,
    /// "Use", and Combine with the grenades of a page that is full. The game
    /// writes it over them (`0x004DDE20`) and tidies.
    #[test]
    fn a_launcher_taken_over_its_grenades_has_room_for_both_halves() {
        let _turn = serial();
        let owner = fresh_owner();
        let view = holds(owner, &[HANDGUN, 92, 44, GRENADES, 83, 83, 86, 83, 44, 86, 0, 0], 0, 0);

        write(view, 3, LAUNCHER, 5);
        about_to_tidy(view);
        assert_eq!(in_hand(view), Some(HANDGUN));

        game_organizes(view);
        assert_eq!(held(owner), [LAUNCHER, TAIL, HANDGUN, 92, 44, 83, 86, 83, 44, 86, 83, 0]);
    }

    /// The weapon in hand by its place in the store, which is what puts it in
    /// view again once the list is gone.
    fn equipped(owner: usize) -> Option<i32> {
        registry::with_view(view_of(owner, FIRST), |window| {
            window.equipped().and_then(|index| window.store().get(index)).map(|item| item.id)
        })
        .unwrap()
    }

    /// The last single item is what goes, unless it is the weapon in hand.
    #[test]
    fn the_weapon_in_hand_stays_if_anything_else_can_go() {
        let _turn = serial();
        let owner = fresh_owner();
        let view = holds(owner, &[0, 0, 31, GRENADES, 92, 93, 94, HANDGUN], 2, 5);
        assert_eq!(in_hand(view), Some(HANDGUN));

        write(view, 1, LAUNCHER, 5);
        about_to_tidy(view);
        assert_eq!(in_hand(view), Some(HANDGUN));

        game_organizes(view);
        assert_eq!(held(owner)[..8], [94, 0, LAUNCHER, TAIL, 31, 92, 93, HANDGUN]);
    }

    /// Two more pairs on the page, and the weapon in hand is all that can go.
    #[test]
    fn the_weapon_in_hand_goes_to_another_page_still_in_hand() {
        let _turn = serial();
        let owner = fresh_owner();
        let view = holds(owner, &[6, TAIL, 5, TAIL, GRENADES, HANDGUN, 44, 0, 0], 0, 5);

        write(view, 4, LAUNCHER, 5);
        about_to_tidy(view);
        assert_eq!(in_hand(view), None);
        assert_eq!(equipped(owner), Some(HANDGUN));

        game_organizes(view);
        assert_eq!(held(owner)[..9], [6, TAIL, 5, TAIL, LAUNCHER, TAIL, 44, HANDGUN, 0]);
        assert_eq!(equipped(owner), Some(HANDGUN));
    }

    /// What is about to be cleared away needs no room, and is not carried off
    /// to another page, where nothing would clear it.
    #[test]
    fn what_is_used_up_makes_the_room_itself() {
        let _turn = serial();
        let owner = fresh_owner();
        let view = holds(owner, &[31, GRENADES, 92, 93, 94, 33], 0, -1);

        write(view, 1, LAUNCHER, 5);
        write(view, 5, 33, 0);
        about_to_tidy(view);
        assert_eq!(held(owner)[..7], [31, LAUNCHER, 92, 93, 94, 33, 0]);
    }

    /// Every way the three rows in view can be filled, a launcher written over
    /// every single item in them, every other thing in hand, and every number
    /// of free slots elsewhere: the six fit whenever there was a slot for what
    /// is in the way, nothing is lost or made, and what was in hand still is.
    #[test]
    fn the_six_fit_whenever_there_is_room_anywhere() {
        const ROWS: [[i32; 2]; 5] = [[0, 0], [30, 0], [0, 31], [32, 33], [LAUNCHER, TAIL]];

        let _turn = serial();
        let owner = fresh_owner();
        let mut moved = 0;

        for layout in 0..5usize.pow(3) {
            let page = [layout % 5, layout / 5 % 5, layout / 25].map(|row| ROWS[row]).concat();

            let singles = |slot: &usize| (30..34).contains(&page[*slot]);

            for over in (0..BAG_SIZE).filter(singles) {
                for hand in (0..BAG_SIZE).filter(singles).filter(|&slot| slot != over).map(Some).chain([None]) {
                    for free in 0..=2 {
                        let mut ids = page.clone();
                        ids.extend([80, 81, 82, 83, 84, 85].map(|id| if id < 80 + free { 0 } else { id }));
                        let case = format!("{ids:?} over {over} with {hand:?} in hand");

                        let view = holds(owner, &ids, 0, hand.map_or(-1, |slot| slot as i32));
                        write(view, over, LAUNCHER, 5);
                        let mut before = held(owner);
                        let fitted = slots_taken(unsafe { &(*view).items }) <= BAG_SIZE;

                        about_to_tidy(view);
                        let fits = slots_taken(unsafe { &(*view).items }) <= BAG_SIZE;
                        let mut after = held(owner);

                        assert_eq!(fits, fitted || free > 0, "{case}");
                        assert_eq!(equipped(owner), hand.map(|slot| page[slot]), "{case}");
                        if fitted || !fits {
                            assert_eq!(after, before, "{case}: nothing to do");
                        }
                        before.sort();
                        after.sort();
                        assert_eq!(after, before, "{case}");

                        if fits {
                            game_organizes(view);
                            moved += usize::from(!fitted);
                        }
                    }
                }
            }
        }

        assert!(moved > 0);
    }

    /// The box is a bag like the others, kept in another place.
    #[cfg(feature = "itembox")]
    #[test]
    fn the_box_makes_room_too() {
        let _turn = serial();
        item_box::enable(12);
        item_box::set_contents((30..39).map(|id| Item { id, count: 1 }).collect());
        let view = item_box::view();

        write(view, 2, LAUNCHER, 5);
        about_to_tidy(view);
        game_organizes(view);

        let there = item_box::with_window(view, |window| {
            window.store().as_slice().iter().map(|item| item.id).collect::<Vec<_>>()
        });
        assert_eq!(there.unwrap(), [LAUNCHER, TAIL, 30, 31, 33, 34, 36, 37, 38, 35, 0, 0]);

        item_box::switch_off();
    }

    /// A bag that is not one of ours has no other page, and the game never
    /// hands over nothing at all.
    #[test]
    fn a_bag_of_somebody_else_is_left_alone() {
        let _turn = serial();
        fresh_owner();
        item_box::switch_off();

        let mut bag = Bag::from_bytes(&[0; 64]);
        bag.items = [LAUNCHER, 31, 32, 33, 34, 35].map(|id| Item { id, count: 1 });
        let before = bag;
        about_to_tidy(&bag);
        assert_eq!(bag, before);

        about_to_tidy(std::ptr::null());
    }
}
