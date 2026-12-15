//! Letting the game hand the partner a handgun it cannot see.
//!
//! `0x0057F5A0` takes no arguments and answers nothing. It fetches the
//! partner's bag through the accessor, walks the six slots for item 3 and,
//! failing that, again for item 4 (`cmp dword ptr [ebx], 3` at `0x0057F61F`,
//! `cmp dword ptr [edi], 4` at `0x0057F64D`), and equips the slot it found
//! (`0x004DB2F0`, then `0x0050D870` on the partner). It is case 13 of the
//! dispatcher at `0x00583260`, and its only caller.
//!
//! Items 3 and 4 are the two handguns. With the partner's handgun on the
//! other page of their inventory, the walk found neither and the partner was
//! left as they were.
//!
//! Nothing is reimplemented: before the routine runs, the partner's window is
//! moved onto the handgun the routine would have chosen, three before four,
//! and the routine then finds it among its six. The window is left there,
//! which is where it would rest anyway once the weapon is equipped.
//!
//! What the partner had equipped is forgotten first. Every accessor call
//! brings a window back onto its equipped item, and the routine's first act
//! is to call one: with the old weapon still on record the window would be
//! back on it before the walk began. The routine equips the handgun itself a
//! few instructions later, and it is only helped here when a handgun is
//! there for it to find.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::log_info;
use crate::game::inventory::Bag;
use crate::store::registry;

/// The ids the routine looks for, in its order.
const HANDGUNS: [i32; 2] = [3, 4];

static CONTINUE: AtomicUsize = AtomicUsize::new(0);
/// The global the displaced instruction reads, `mov ecx, [0xDCBF44]`.
static OWNER_HOLDER: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Relaxed);
}

pub fn set_owner_holder(address: usize) {
    OWNER_HOLDER.store(address, Ordering::Relaxed);
}

/// Trampoline over the start of the routine.
///
/// # Safety
/// Reached only through the detour written over its first instruction, which
/// is redone here from the address table before control returns. Every
/// register and the flags are as the routine's caller left them.
#[unsafe(naked)]
pub unsafe extern "C" fn equip_stub() {
    core::arch::naked_asm!(
        "pushfd",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "call {prepare}",
        "mov esp, ebp",
        "popad",
        "popfd",
        // `mov ecx, [0xDCBF44]`, the instruction this replaced.
        "mov ecx, dword ptr [{holder}]",
        "mov ecx, [ecx]",
        "jmp dword ptr [{continue_at}]",
        prepare = sym prepare,
        holder = sym OWNER_HOLDER,
        continue_at = sym CONTINUE,
    )
}

extern "C" fn prepare() {
    let _ = std::panic::catch_unwind(|| {
        if crate::hook::panel::screen_holds_the_window() {
            return;
        }

        let Some(view) = crate::hook::accessor::view_of_partner() else {
            return;
        };

        if let Some(id) = bring_handgun(view) {
            log_info!("The partner's handgun (item {id}) was out of view; their window moved onto it.");
        }
    });
}

/// Moves the window onto the handgun the routine would pick, if it holds one
/// the six do not show. Answers the id it moved to.
fn bring_handgun(view: *const Bag) -> Option<i32> {
    registry::with_view(view, |window| {
        if window.is_pinned() {
            return None;
        }

        // Three anywhere beats four anywhere, as in the routine's two walks.
        let (id, index) = HANDGUNS
            .iter()
            .find_map(|&id| window.store().find(id).map(|index| (id, index)))?;

        if window.visible_slot(index).is_some() {
            return None;
        }

        window.unequip();
        window.reveal(index);
        Some(id)
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::Item;
    use crate::store::registry::tests::{fresh_owner, game_writes, serial, view_of, SECOND};

    fn partner_with(extra: &[(usize, i32)]) -> *mut Bag {
        let owner = fresh_owner();
        game_writes(owner, SECOND, &[0x30, 0x31, 0x32, 0x33, 0x34, 0x35]);

        let view = view_of(owner, SECOND);
        registry::with_view(view, |window| {
            for &(index, id) in extra {
                window.store_mut().set(index, Item { id, count: 1 });
            }
        });
        view
    }

    fn shown(view: *const Bag) -> Vec<i32> {
        let bag = unsafe { view.read_volatile() };
        bag.items.iter().map(|item| item.id).collect()
    }

    /// What the stand-in below finds in `ecx` after the displaced
    /// `mov ecx, [0xDCBF44]` is redone against this instead.
    static STAND_IN_OWNER: usize = 7;

    /// Stands in for the rest of `0x0057F5A0`: answers what it was given in
    /// `ecx`.
    #[unsafe(naked)]
    unsafe extern "C" fn rest_of_routine() {
        core::arch::naked_asm!("mov eax, ecx", "ret")
    }

    /// Enters the stub with a known value in every register the routine's
    /// caller expects back, and answers `ecx` as the routine received it in
    /// the low half and how many registers came back changed in the high.
    #[unsafe(naked)]
    unsafe extern "C" fn enter_and_watch() -> u32 {
        core::arch::naked_asm!(
            "push ebx",
            "push esi",
            "push edi",
            "push ebp",
            "mov ebx, 0x11111111",
            "mov esi, 0x22222222",
            "mov edi, 0x33333333",
            "mov ebp, 0x44444444",
            "mov edx, 0x55555555",
            "call {stub}",
            "and eax, 0xFFFF",
            "cmp ebx, 0x11111111",
            "je 2f",
            "add eax, 0x10000",
            "2:",
            "cmp esi, 0x22222222",
            "je 3f",
            "add eax, 0x10000",
            "3:",
            "cmp edi, 0x33333333",
            "je 4f",
            "add eax, 0x10000",
            "4:",
            "cmp ebp, 0x44444444",
            "je 5f",
            "add eax, 0x10000",
            "5:",
            "cmp edx, 0x55555555",
            "je 6f",
            "add eax, 0x10000",
            "6:",
            "pop ebp",
            "pop edi",
            "pop esi",
            "pop ebx",
            "ret",
            stub = sym equip_stub,
        )
    }

    #[test]
    fn the_stub_leaves_every_register_alone_and_redoes_the_displaced_load() {
        let _turn = serial();
        set_owner_holder(&STAND_IN_OWNER as *const usize as usize);
        set_continue(rest_of_routine as unsafe extern "C" fn() as usize);

        // Many rounds: a stack left one word off survives a call or two.
        for round in 0..2000 {
            // Safety: the stub is entered as the detour enters it, with the
            // return address on top of the stack and nothing else.
            let answer = unsafe { enter_and_watch() };
            assert_eq!(answer >> 16, 0, "registers changed, round {round}");
            assert_eq!(answer & 0xFFFF, 7, "round {round}");
        }
    }

    #[test]
    fn a_handgun_on_the_other_page_is_brought_into_the_six() {
        let _turn = serial();
        let view = partner_with(&[(9, 4)]);

        assert_eq!(bring_handgun(view), Some(4));
        assert!(shown(view).contains(&4));
    }

    /// The routine's own first call is an accessor, and an accessor brings
    /// the window back onto whatever is on record as equipped.
    #[test]
    fn the_window_stays_on_the_handgun_when_the_game_asks_for_the_bag_again() {
        let _turn = serial();
        let owner = fresh_owner();
        game_writes(owner, SECOND, &[0x30, 0x31, 0x32, 0x33, 0x34, 0x35]);
        let view = view_of(owner, SECOND);
        unsafe { (*view).equipped_index = 0 };
        registry::with_view(view, |window| {
            window.store_mut().set(10, Item { id: 3, count: 1 });
        });

        assert_eq!(bring_handgun(view), Some(3));

        // What 0x004DCA00 does at the top of the routine.
        let again = view_of(owner, SECOND);
        assert!(shown(again).contains(&3));
    }

    #[test]
    fn three_is_chosen_over_four_wherever_they_are() {
        let _turn = serial();
        // Four is already in view; three is not. The routine prefers three.
        let view = partner_with(&[(5, 4), (10, 3)]);

        assert_eq!(bring_handgun(view), Some(3));
        assert!(shown(view).contains(&3));
    }

    #[test]
    fn a_handgun_already_in_view_moves_nothing() {
        let _turn = serial();
        let view = partner_with(&[(2, 3)]);

        assert_eq!(bring_handgun(view), None);
        assert_eq!(registry::with_view(view, |window| window.position()), Some(0));
    }

    #[test]
    fn no_handgun_moves_nothing() {
        let _turn = serial();
        let view = partner_with(&[]);

        assert_eq!(bring_handgun(view), None);
        assert_eq!(registry::with_view(view, |window| window.position()), Some(0));
    }
}
