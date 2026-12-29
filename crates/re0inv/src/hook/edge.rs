//! A press of "down" that the list has no row for.
//!
//! The game's step down adds two to the selection and gives up if that is six
//! or more:
//!
//! ```asm
//! 0x005E20D6  mov eax, [edi+0x2B4]    ; the selection
//! 0x005E20DC  add eax, 2
//! 0x005E20DF  cmp eax, 6
//! 0x005E20E2  jge 0x005E510E          ; nothing to do: the end of the step
//! ```
//!
//! That jump is where the rows out of view come in, so it leads here first.
//! There are three of them: the second item of a Combine and the partner's
//! half are picked by the same code, with selections of their own.
//!
//! By then the game has settled what the mod would have to guess. The press is
//! whatever its menus take for "down": the arrow, S, the 2 of the number pad,
//! the d-pad, the stick. No message is up, nothing was confirmed or cancelled
//! in the same frame, and the selection was on the bottom row before the
//! press, not brought there by it.
//!
//! The mod used to read the keyboard and the controller itself, from its own
//! thread, every forty milliseconds. A tap shorter than that could fall
//! between two looks, and the list stayed where it was.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::log_warn;
use crate::hook::patch::Patch;

/// What each of the three is a step in, in the order of
/// `Addresses::menu_no_row_below`.
const LISTS: [&str; 3] = ["the list", "the second item", "the other half"];

/// "Down" among what was pressed, from a key or a button and from the stick
/// (`test ebx, 0x40040` at `0x005E20BD`).
const DOWN: u32 = 0x40040;

/// Where the jumps led, and where the stub goes on to.
static END_OF_STEP: AtomicUsize = AtomicUsize::new(0);

/// `jge` from `from` to `to`, by the distance from the end of it.
fn jump_if_not_below(from: usize, to: usize) -> [u8; 6] {
    let distance = (to as u32).wrapping_sub(from as u32 + 6).to_le_bytes();
    [0x0F, 0x8D, distance[0], distance[1], distance[2], distance[3]]
}

/// Leads the three jumps through here, each only if it is what is expected.
///
/// # Safety
/// `at` must be the addresses of the three jumps in the running build and
/// `end` where they lead, mapped and decrypted, with no step of the menu under
/// way.
pub unsafe fn listen(patches: &mut Vec<Patch>, at: &[usize; 3], end: usize) {
    END_OF_STEP.store(end, Ordering::Relaxed);
    let stub = no_row_below_stub as unsafe extern "C" fn() as usize;

    for (list, &at) in LISTS.iter().zip(at) {
        match Patch::write_expecting(at, &jump_if_not_below(at, end), &jump_if_not_below(at, stub)) {
            Some(patch) => patches.push(patch),
            None => log_warn!("Pressing down past the last row of {list} will not scroll."),
        }
    }
}

/// On the way from a refused step to its end.
///
/// # Safety
/// Reached only through the three jumps, with what was pressed this frame in
/// `esi`. Every register is put back.
#[unsafe(naked)]
unsafe extern "C" fn no_row_below_stub() {
    core::arch::naked_asm!(
        "pushfd",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        // One argument, and the stack still aligned at the call.
        "sub esp, 12",
        "push esi",
        "call {handler}",
        "mov esp, ebp",
        "popad",
        "popfd",
        "jmp dword ptr [{end}]",
        handler = sym no_row_below,
        end = sym END_OF_STEP,
    )
}

/// `pressed` has a key only in the frame it went down. The step itself goes by
/// `ebx`, where a key held comes back again and again, so holding it stops at
/// the last row in view and the next one takes a press of its own.
extern "C" fn no_row_below(pressed: u32) {
    if pressed & DOWN != 0 {
        let _ = std::panic::catch_unwind(crate::core::input::scroll_or_wrap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three as they are in the game's code, against where the table says
    /// they are: an address that is off by anything asks for other bytes.
    #[test]
    fn the_jumps_expected_are_the_ones_in_the_game() {
        use crate::game::{addresses, build};

        let build = build::Build { stamp: build::SUPPORTED.to_string() };
        let game = addresses::for_build(&build).unwrap();
        let jumps = [
            [0x0F, 0x8D, 0x26, 0x30, 0x00, 0x00],
            [0x0F, 0x8D, 0x33, 0x04, 0x00, 0x00],
            [0x0F, 0x8D, 0x63, 0x14, 0x00, 0x00],
        ];
        for (at, bytes) in game.menu_no_row_below.into_iter().zip(jumps) {
            assert_eq!(jump_if_not_below(at, game.menu_show_selection), bytes, "0x{at:08X}");
        }

        // Backwards too: the mod may be loaded below the game's code.
        assert_eq!(jump_if_not_below(0x1006, 0x1000), [0x0F, 0x8D, 0xF4, 0xFF, 0xFF, 0xFF]);
    }

    /// A step down of the game's, from the comparison on: takes what was
    /// pressed and where the selection would go. Answers 1 if it went there,
    /// and the sum of the two if not: what the end of the step has in `esi`
    /// and `eax`.
    #[cfg(feature = "itembox")]
    struct StepDown {
        code: Vec<u8>,
        patches: Vec<Patch>,
    }

    #[cfg(feature = "itembox")]
    impl StepDown {
        fn new() -> StepDown {
            use crate::win32::{VirtualProtect, PAGE_EXECUTE_READWRITE};

            // push esi; mov esi, [esp+8]; mov eax, [esp+12]; cmp eax, 6
            let mut code = vec![0x56, 0x8B, 0x74, 0x24, 0x08, 0x8B, 0x44, 0x24, 0x0C, 0x83, 0xF8, 0x06];
            let jump = code.len();
            code.extend([0; 6]);
            // mov eax, 1; jmp short past the next
            code.extend([0xB8, 0x01, 0x00, 0x00, 0x00, 0xEB, 0x02]);
            let end = code.len();
            // the end of the step: add eax, esi; then pop esi; ret
            code.extend([0x01, 0xF0, 0x5E, 0xC3]);

            let base = code.as_ptr() as usize;
            code[jump..jump + 6].copy_from_slice(&jump_if_not_below(base + jump, base + end));

            let mut before = 0;
            let page = code.as_ptr() as *const std::ffi::c_void;
            assert_ne!(unsafe { VirtualProtect(page, code.len(), PAGE_EXECUTE_READWRITE, &mut before) }, 0);

            // The other two are not there, and nothing is written over what is.
            static NOTHING_HERE: [u8; 6] = [0x90; 6];
            let other = NOTHING_HERE.as_ptr() as usize;
            let mut patches = Vec::new();
            unsafe { listen(&mut patches, &[other, base + jump, other], base + end) };
            assert_eq!(patches.len(), 1);

            StepDown { code, patches }
        }

        fn take(&self, pressed: u32, to: u32) -> u32 {
            let routine: unsafe extern "C" fn(u32, u32) -> u32 =
                unsafe { std::mem::transmute(self.code.as_ptr()) };
            unsafe { routine(pressed, to) }
        }
    }

    #[cfg(feature = "itembox")]
    impl Drop for StepDown {
        fn drop(&mut self) {
            for patch in &self.patches {
                assert!(unsafe { patch.revert() });
            }
        }
    }

    /// Over a box of twelve with something in every slot: a press past the
    /// last row shows the next one, a key held does not, and neither does a
    /// step that has a row to go to.
    #[cfg(feature = "itembox")]
    #[test]
    fn a_press_past_the_last_row_shows_the_next_one() {
        use crate::feature::item_box;
        use crate::game::inventory::Item;
        use crate::hook::panel::tests::FakeMenu;
        use crate::hook::panel::PHASE_PARTNER_HALF;

        let _turn = crate::store::registry::tests::serial();
        item_box::enable(12);
        item_box::set_contents((43..55).map(|id| Item { id, count: 1 }).collect());
        item_box::open_from_typewriter();
        let mut menu = FakeMenu::new();
        menu.phase(PHASE_PARTNER_HALF);
        menu.partner_cursor(4);
        let first_shown = || item_box::state().map(|(position, ..)| position);

        let step = StepDown::new();
        const KEY: u32 = 0x40;
        const STICK: u32 = 0x40000;

        // A row to go to: the game moves the selection, and nothing scrolls.
        assert_eq!(step.take(KEY, 5), 1);
        assert_eq!(first_shown(), Some(0));

        // None: the end of the step, with everything as it was.
        assert_eq!(step.take(KEY, 6), KEY + 6);
        assert_eq!(first_shown(), Some(2));
        assert_eq!(step.take(STICK | 0x100, 7), (STICK | 0x100) + 7);
        assert_eq!(first_shown(), Some(4));

        // Held: down is not among what was pressed this frame.
        assert_eq!(step.take(0, 6), 6);
        assert_eq!(step.take(0x10 | 0x80 | 0x20, 6), 0xB0 + 6);
        assert_eq!(first_shown(), Some(4));

        // The last row there is, and then back to the first.
        step.take(KEY, 6);
        assert_eq!(first_shown(), Some(6));
        step.take(KEY, 6);
        assert_eq!(first_shown(), Some(0));

        // Anywhere but in a list the press is nobody's.
        menu.phase(6);
        step.take(KEY, 6);
        assert_eq!(first_shown(), Some(0));

        drop(step);
        item_box::abandon();
        item_box::switch_off();
    }
}
