//! Around the step in which the item list takes in the player's keys.
//!
//! The list's routine (`0x005E1D10`) runs every frame the list is up. It
//! gathers what was pressed, reads the phase (`0x005E1E8E`) and goes to the
//! code for it, which moves the selection or acts on it. All of that code ends
//! at `0x005E510E`, where the panel is made to show the result.
//!
//! # What has to be right
//!
//! The selection must not rest on the second half of a two-slot item. The
//! game's step down does not look where it lands (`0x005E20D6`), and from the
//! right column it lands there. Confirming then opens the actions of the
//! filler, id 180: "Examine" asks for its data, there is none, and the game
//! closes (`0x005F5ABE`).
//!
//! The mod's own thread used to be the only one to look, every forty
//! milliseconds, and the game takes a confirm three frames after a step. At
//! sixty frames a second that is fifty milliseconds: enough, on a computer
//! with nothing else to do.
//!
//! # Where it is made right
//!
//! After the keys, before anything is drawn: a step down the right column then
//! ends on the item, as the game's own step up does. And before the keys, for
//! whatever moved the items or the selection since the frame before: a scroll
//! asked for from the mod's thread, or a screen the list has come back from.

use std::sync::atomic::{AtomicUsize, Ordering};

/// `mov eax, [edi+0x294]`: the phase.
pub const READ_PHASE: [u8; 6] = [0x8B, 0x87, 0x94, 0x02, 0x00, 0x00];

/// `lea esi, [edi+0x3F4]`: the first of the tabs, whose marks are redone first.
pub const FIRST_TAB: [u8; 6] = [0x8D, 0xB7, 0xF4, 0x03, 0x00, 0x00];

/// The instructions after those two.
static AFTER_START: AtomicUsize = AtomicUsize::new(0);
static AFTER_END: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(after_start: usize, after_end: usize) {
    AFTER_START.store(after_start, Ordering::Relaxed);
    AFTER_END.store(after_end, Ordering::Relaxed);
}

/// Stands in for the read of the phase.
///
/// # Safety
/// Reached only through the jump written over that instruction, so `edi` is
/// the menu object. `ebx` and `esi` hold what was pressed. Every register is
/// put back, and then the phase is read, after whatever the handler did.
#[unsafe(naked)]
pub unsafe extern "C" fn start_stub() {
    core::arch::naked_asm!(
        "pushfd",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "call {handler}",
        "mov esp, ebp",
        "popad",
        "popfd",
        "mov eax, [edi + 0x294]",
        "jmp dword ptr [{continue_at}]",
        handler = sym settle,
        continue_at = sym AFTER_START,
    )
}

/// Stands in for the first instruction after the keys have acted.
///
/// # Safety
/// As `start_stub`; `edi` is still the menu object, and nothing else is read
/// again before it is written.
#[unsafe(naked)]
pub unsafe extern "C" fn end_stub() {
    core::arch::naked_asm!(
        "pushfd",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "call {handler}",
        "mov esp, ebp",
        "popad",
        "popfd",
        "lea esi, [edi + 0x3F4]",
        "jmp dword ptr [{continue_at}]",
        handler = sym settle,
        continue_at = sym AFTER_END,
    )
}

extern "C" fn settle() {
    let _ = std::panic::catch_unwind(crate::core::input::settle_selection);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the rest of the routine: writes down what it was handed.
    #[unsafe(naked)]
    unsafe extern "C" fn rest() {
        core::arch::naked_asm!(
            "mov [edi], eax",
            "mov [edi + 4], ebx",
            "mov [edi + 8], ecx",
            "mov [edi + 12], edx",
            "mov [edi + 16], esi",
            "mov [edi + 20], edi",
            "mov [edi + 24], ebp",
            "ret",
        )
    }

    /// Goes through a stub with a value of its own in every register.
    #[unsafe(naked)]
    unsafe extern "C" fn through(_stub: unsafe extern "C" fn(), _menu: *mut u32) {
        core::arch::naked_asm!(
            "push ebx",
            "push edi",
            "push esi",
            "push ebp",
            "mov edi, [esp + 24]",
            "push dword ptr [esp + 20]",
            "mov eax, 0x11111111",
            "mov ebx, 0x22222222",
            "mov ecx, 0x33333333",
            "mov edx, 0x44444444",
            "mov esi, 0x55555555",
            "mov ebp, 0x66666666",
            "call dword ptr [esp]",
            "add esp, 4",
            "pop ebp",
            "pop esi",
            "pop edi",
            "pop ebx",
            "ret",
        )
    }

    /// Each stub runs the instruction it was written over, and changes
    /// nothing else: what was pressed is in `ebx` and `esi` at the first.
    #[test]
    fn the_list_goes_on_as_if_it_had_not_been_touched() {
        let _turn = crate::store::registry::tests::serial();
        let rest = rest as unsafe extern "C" fn() as usize;
        set_continue(rest, rest);

        let mut menu = [0u32; 0x300 / 4];
        menu[0x294 / 4] = 11;
        let at = menu.as_ptr() as usize as u32;

        unsafe { through(start_stub, menu.as_mut_ptr()) };
        assert_eq!(
            menu[..7],
            [11, 0x2222_2222, 0x3333_3333, 0x4444_4444, 0x5555_5555, at, 0x6666_6666]
        );

        unsafe { through(end_stub, menu.as_mut_ptr()) };
        assert_eq!(
            menu[..7],
            [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444, at + 0x3F4, at, 0x6666_6666]
        );
    }

    /// Neither side of the keys leaves the selection on the empty half of a
    /// two-slot item, and neither moves it from anywhere else.
    #[cfg(feature = "itembox")]
    #[test]
    fn the_selection_never_stays_on_the_empty_half() {
        use crate::feature::item_box;
        use crate::game::inventory::{Item, SLOT_TWO_FILLER};
        use crate::hook::panel::tests::FakeMenu;
        use crate::hook::panel::{Selection, PHASE_PARTNER_HALF};

        let _turn = crate::store::registry::tests::serial();
        let rest = rest as unsafe extern "C" fn() as usize;
        set_continue(rest, rest);

        let item = |id| if id == 0 { Item::EMPTY } else { Item { id, count: 1 } };
        item_box::enable(12);
        item_box::set_contents([43, 0, 5, SLOT_TWO_FILLER, 0, 44].map(item).to_vec());
        item_box::open_from_typewriter();

        for stub in [start_stub as unsafe extern "C" fn(), end_stub] {
            for (from, to) in [(0, 0), (1, 1), (2, 2), (3, 2), (4, 4), (5, 5)] {
                let mut menu = FakeMenu::new();
                menu.phase(PHASE_PARTNER_HALF);
                menu.partner_cursor(from);

                unsafe { through(stub, menu.object()) };

                assert_eq!(Selection::OtherHalf.slot(), Some(to), "from slot {from}");
            }
        }

        item_box::abandon();
        item_box::switch_off();
    }
}
