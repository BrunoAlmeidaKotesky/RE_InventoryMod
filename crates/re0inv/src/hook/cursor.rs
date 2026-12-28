//! Keeping the selection among the six when it moves down.
//!
//! # The crash this exists for
//!
//! With a two-slot item on the bottom row: down the right column to it, then
//! up, right, down. The game asked its bag for a seventh slot, and its own
//! bounds check (`0x004DD648`) ended it.
//!
//! # How the game gets there
//!
//! Moving up onto the tail of a two-slot item, the game pulls the selection
//! onto the head and notes in a byte that it belongs in the right column
//! (`0x005E206C`). The next step down goes back there, if what it lands on
//! takes one slot:
//!
//! ```asm
//! 0x005E20D6  mov eax, [edi+0x2B4]        ; the selection
//! 0x005E20DC  add eax, 2
//! 0x005E20DF  cmp eax, 6
//! 0x005E20E2  jge 0x005E510E              ; on the bottom row already
//! 0x005E20E8  cmp byte ptr [edi+0x2C4], 1 ; belongs in the right column?
//! 0x005E20EF  mov [edi+0x2B4], eax
//! 0x005E20F5  jne 0x005E214E
//!             ...                         ; eax: the slots what is there takes
//! 0x005E213C  cmp eax, 1
//! 0x005E213F  jne 0x005E214E
//! 0x005E2141  inc dword ptr [edi+0x2B4]
//! 0x005E2147  mov byte ptr [edi+0x2C4], 0
//! ```
//!
//! That trusts the selection to be in the left column while the byte is set.
//! It need not be: stepping right from a single item leaves the byte alone
//! (`0x005E22E9`), so up, right and down from a pulled selection does the
//! `inc` from the right column. In a bag of six the byte is never set on the
//! bottom row, because nothing moves up onto it, and one too many is still
//! inside the bag. Here it is: the mod pulls the selection off a tail there
//! too, and a scroll puts other rows under a selection that stays. Then the
//! steps are 3, 5, 6.
//!
//! The second item of a Combine and the partner's half are picked by the same
//! code, with fields of their own.
//!
//! # What changes
//!
//! One byte in each of the three. `eax` has just compared equal to 1, so
//! `or [selection], eax` still goes from the left column to the right one, and
//! leaves alone a selection that is there already.

use crate::core::logging::log_warn;
use crate::hook::patch::Patch;

/// One of the three selections the screen keeps, by its fields in the menu.
struct Selection {
    name: &'static str,
    slot: u32,
    /// The byte that says it belongs in the right column.
    column: u32,
}

/// In the order of `Addresses::menu_step_down`.
const SELECTIONS: [Selection; 3] = [
    Selection { name: "the list", slot: 0x2B4, column: 0x2C4 },
    Selection { name: "the second item", slot: 0x2B8, column: 0x2C5 },
    Selection { name: "the other half", slot: 0x2BC, column: 0x2C6 },
];

/// `inc dword ptr [edi+slot]`, and the `or dword ptr [edi+slot], eax` that
/// differs from it in this byte alone.
const INC: u8 = 0xFF;
const OR_EAX: u8 = 0x09;

/// The end of a step down, from the comparison that leaves 1 in `eax`.
fn end_of_step(selection: &Selection, operation: u8) -> [u8; 18] {
    let slot = selection.slot.to_le_bytes();
    let column = selection.column.to_le_bytes();

    [
        0x83, 0xF8, 0x01, // cmp eax, 1
        0x75, 0x0D, // jne past the end
        operation, 0x87, slot[0], slot[1], slot[2], slot[3], //
        0xC6, 0x87, column[0], column[1], column[2], column[3], 0x00, // mov byte ptr [edi+column], 0
    ]
}

/// Changes the three steps down, each only if its code is what is expected.
///
/// # Safety
/// `at` must be the addresses of the three comparisons in the running build,
/// mapped and decrypted, with no step of the menu under way.
pub unsafe fn stay_among_the_six(patches: &mut Vec<Patch>, at: &[usize; 3]) {
    for (selection, &at) in SELECTIONS.iter().zip(at) {
        match Patch::write_expecting(at, &end_of_step(selection, INC), &end_of_step(selection, OR_EAX)) {
            Some(patch) => patches.push(patch),
            None => log_warn!("Moving down in {} stays as the game has it.", selection.name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win32::{VirtualProtect, PAGE_EXECUTE_READWRITE};

    /// Runs the end of a step on a menu with this selection, the byte set,
    /// and what the item in that slot takes in `eax`. The code is written
    /// over with `patch`, as in the game, when there is one.
    fn run(selection: &Selection, patched: bool, slot: u32, takes: u32) -> (u32, bool) {
        // push ebp; mov ebp, esp; push edi; mov edi, [ebp+8]; mov eax, [ebp+12]
        let mut code = vec![0x55, 0x89, 0xE5, 0x57, 0x8B, 0x7D, 0x08, 0x8B, 0x45, 0x0C];
        let step = code.len();
        code.extend(end_of_step(selection, INC));
        // pop edi; pop ebp; ret
        code.extend([0x5F, 0x5D, 0xC3]);

        let mut before = 0;
        let page = code.as_ptr() as *const std::ffi::c_void;
        assert_ne!(unsafe { VirtualProtect(page, code.len(), PAGE_EXECUTE_READWRITE, &mut before) }, 0);

        let mut patches = Vec::new();
        if patched {
            let at = code.as_ptr() as usize + step;
            let of_this_one = std::array::from_fn(|index| {
                if SELECTIONS[index].slot == selection.slot { at } else { NOTHING_HERE.as_ptr() as usize }
            });
            unsafe { stay_among_the_six(&mut patches, &of_this_one) };
            assert_eq!(patches.len(), 1, "only the one whose code is there");
        }

        let mut menu = vec![0u8; 0x300];
        let (at, column) = (selection.slot as usize, selection.column as usize);
        menu[at..at + 4].copy_from_slice(&slot.to_le_bytes());
        menu[column] = 1;

        let routine: unsafe extern "C" fn(*mut u8, u32) = unsafe { std::mem::transmute(code.as_ptr()) };
        unsafe { routine(menu.as_mut_ptr(), takes) };

        for patch in &patches {
            assert!(unsafe { patch.revert() });
        }
        assert_eq!(code[step..step + 18], end_of_step(selection, INC), "put back as it was");

        let after = u32::from_le_bytes(menu[at..at + 4].try_into().unwrap());
        (after, menu[column] == 1)
    }

    /// Read at `0x005E213C`, `0x005E4D2F` and `0x005E3D2D`.
    #[test]
    fn what_is_expected_is_what_the_game_has() {
        let games: [[u8; 18]; 3] = [
            [0x83, 0xF8, 0x01, 0x75, 0x0D, 0xFF, 0x87, 0xB4, 0x02, 0, 0, 0xC6, 0x87, 0xC4, 0x02, 0, 0, 0],
            [0x83, 0xF8, 0x01, 0x75, 0x0D, 0xFF, 0x87, 0xB8, 0x02, 0, 0, 0xC6, 0x87, 0xC5, 0x02, 0, 0, 0],
            [0x83, 0xF8, 0x01, 0x75, 0x0D, 0xFF, 0x87, 0xBC, 0x02, 0, 0, 0xC6, 0x87, 0xC6, 0x02, 0, 0, 0],
        ];
        assert_eq!([0, 1, 2].map(|index| end_of_step(&SELECTIONS[index], INC)), games);
    }

    /// Eighteen bytes that are not a step down.
    static NOTHING_HERE: [u8; 18] = [0xCC; 18];

    /// What ended the game: the bottom row's right column, and one more.
    #[test]
    fn the_games_own_step_goes_past_the_sixth_slot() {
        for selection in &SELECTIONS {
            assert_eq!(run(selection, false, 5, 1), (6, false), "{}", selection.name);
        }
    }

    #[test]
    fn a_step_down_ends_among_the_six_from_either_column() {
        for selection in &SELECTIONS {
            for slot in 2..6 {
                // Back to the right column, which it may be in already.
                assert_eq!(run(selection, true, slot, 1), (slot | 1, false), "{} at {slot}", selection.name);
                // On the head of a two-slot item it stays, and the byte waits.
                assert_eq!(run(selection, true, slot, 2), (slot, true), "{} at {slot}", selection.name);
            }
        }
    }

    /// From the left column, which is where the game means it to be, nothing
    /// is different.
    #[test]
    fn from_the_left_column_the_step_is_the_games_own() {
        for selection in &SELECTIONS {
            for slot in [2, 4] {
                for takes in [1, 2] {
                    let (ours, games) = (run(selection, true, slot, takes), run(selection, false, slot, takes));
                    assert_eq!(ours, games, "{} at {slot}", selection.name);
                }
            }
        }
    }
}
