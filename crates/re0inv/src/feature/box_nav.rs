//! Walking from the inventory into the box, and back, with the arrows.
//!
//! # What the game does
//!
//! The other half of the inventory screen is only ever entered one way:
//! confirm an item, open the action submenu, choose the exchange command.
//! That command's handler, `0x005E3A48`, checks the exchange field, shows the
//! partner's half if it is not showing, puts that half's cursor on its first
//! slot and sets the phase to 7. Pressing left in the played half never
//! leads there. The browsing handler tests for it at `0x005E2158` (`test
//! ebx, 0x80080`) and then, depending on a mode of the screen, either wraps
//! inside the six (`0x005E2185`) or steps from the left column onto the
//! personal item (`mov byte ptr [edi+0x2C8], 1` at `0x005E2224`) and stops.
//!
//! In phase 7, cancelling goes back to the submenu (`mov dword ptr
//! [edi+0x294], 6` at `0x005E50F7`), and moving right wraps inside the six.
//! A finished exchange leaves differently: it calls `0x005DC270` and sets
//! phase 2 itself (`0x005E4440`, `0x005E4445`).
//!
//! With the box in that half, reaching it took four presses each time, and
//! the arrows said it was not there at all.
//!
//! # What this changes, while the box is on screen
//!
//! - Left from the left column of the played half goes into the box, in
//!   every mode of the screen, by jumping to the game's own exchange handler. The slot the selection was
//!   on is the one the exchange will use, exactly as if the command had been
//!   chosen for it. The personal item is not reachable while the box is up;
//!   it cannot be stored, and it is back as soon as the box is closed.
//! - Coming back, by cancelling or by pressing right on the box's right
//!   edge, returns to browsing rather than to a submenu that was never
//!   opened: the same call and the same phase the game uses after an
//!   exchange.
//!
//! Entered through the submenu as before, everything behaves as before.
//!
//! # The list of commands that was never opened
//!
//! `0x005DC270` closes the list of commands, and which one it closes goes by
//! the number written when a list is opened (`+0x32C`, at `0x005E875B`).
//! Through the submenu that is the list just used. By the arrow no list was
//! opened, and the number is the one of the last that was, maybe on an
//! earlier visit. Lists 8 and 9 are those of something being taken, and
//! theirs is an element (`+0x5B4`) the inventory by itself keeps hidden.
//! Told to close, it never finishes, because what is hidden does not move;
//! and the next list to open waits for it (`0x005E2F6C`). So: something
//! taken with "Use", later the box by the arrow and back, and the first item
//! confirmed after that left the screen answering nothing at all.
//!
//! Going in by the arrow therefore puts there a number that is no list.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info};
use crate::game::addresses::Addresses;
use crate::game::inventory::SLOT_TWO_FILLER;
use crate::hook::patch::Patch;

/// `test ebx, 0x80080`: is "left" pressed, in the browsing handler.
const TEST_LEFT: [u8; 6] = [0xF7, 0xC3, 0x80, 0x00, 0x08, 0x00];
/// `mov dword ptr [edi+0x294], 6`: back to the submenu.
const BACK_TO_SUBMENU: [u8; 10] = [0xC7, 0x87, 0x94, 0x02, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00];
/// `test ebx, 0x20020`: is "right" pressed, in the partner half's handler.
const TEST_RIGHT: [u8; 6] = [0xF7, 0xC3, 0x20, 0x00, 0x02, 0x00];

/// The played half's cursor and the partner half's, visible slots 0 to 5.
const OFFSET_CURSOR: usize = 0x2B4;
const OFFSET_PARTNER_CURSOR: usize = 0x2BC;

/// The number of the list of commands last opened, 0 to 9.
const OFFSET_COMMANDS: usize = 0x32C;
/// No list. What opens one and what closes one both do nothing for a number
/// above 9 (`cmp edi, 9` at `0x005E81F5`, `cmp eax, 9` at `0x005DC324`), and
/// opening a list writes its own over it.
const NO_COMMANDS: i32 = 10;

static LEFT_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static ENTER_EXCHANGE: AtomicUsize = AtomicUsize::new(0);
static SUBMENU_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static LEAVE_EXCHANGE: AtomicUsize = AtomicUsize::new(0);
static RIGHT_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static CANCEL_EXCHANGE: AtomicUsize = AtomicUsize::new(0);

/// Set while the partner half was entered by the arrow rather than through
/// the submenu, which is what decides where leaving it goes.
static BY_ARROW: AtomicBool = AtomicBool::new(false);

/// # Safety
/// The addresses must belong to the build actually running, and the code
/// section must be decrypted.
pub unsafe fn install(addresses: &Addresses, patches: &mut Vec<Patch>) {
    LEFT_CONTINUE.store(addresses.menu_browse_left + TEST_LEFT.len(), Ordering::Relaxed);
    ENTER_EXCHANGE.store(addresses.menu_enter_exchange, Ordering::Relaxed);
    SUBMENU_CONTINUE.store(addresses.menu_exchange_cancel + BACK_TO_SUBMENU.len(), Ordering::Relaxed);
    LEAVE_EXCHANGE.store(addresses.menu_leave_exchange, Ordering::Relaxed);
    RIGHT_CONTINUE.store(addresses.menu_exchange_right + TEST_RIGHT.len(), Ordering::Relaxed);
    CANCEL_EXCHANGE.store(addresses.menu_exchange_cancel, Ordering::Relaxed);

    crate::hook::detour::jump_over(
        patches,
        "left in the inventory",
        addresses.menu_browse_left,
        &TEST_LEFT,
        left_stub as unsafe extern "C" fn() as usize,
    );

    crate::hook::detour::jump_over(
        patches,
        "leaving the partner half",
        addresses.menu_exchange_cancel,
        &BACK_TO_SUBMENU,
        cancel_stub as unsafe extern "C" fn() as usize,
    );

    crate::hook::detour::jump_over(
        patches,
        "right in the partner half",
        addresses.menu_exchange_right,
        &TEST_RIGHT,
        right_stub as unsafe extern "C" fn() as usize,
    );
}

/// Forgets the arrow once the partner half has been left by a route that
/// does not pass through `cancel_stub`: a finished exchange sets phase 2
/// itself. Called with the phase each time the screen is looked at.
pub fn observe_phase(phase: i32) {
    static LAST: AtomicUsize = AtomicUsize::new(0);
    const PARTNER_HALF: i32 = 7;

    let last = LAST.swap(phase as usize, Ordering::Relaxed) as i32;
    if last == PARTNER_HALF && phase != PARTNER_HALF && BY_ARROW.swap(false, Ordering::Relaxed) {
        log_debug!("Box: back in the inventory after an exchange.");
    }
}

/// Stands in for the test of "left" in the browsing handler.
///
/// # Safety
/// Reached only through the jump written over that test, with `edi` holding
/// the menu and `ebx` the directions pressed. The jump that follows the test
/// reads its flags, so the test is made again before going on. Going into
/// the box instead jumps to another block of the same handler, at a point
/// where neither has anything pushed.
#[unsafe(naked)]
unsafe extern "C" fn left_stub() {
    core::arch::naked_asm!(
        "test ebx, 0x80080",
        "jz 3f",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "sub esp, 16",
        "mov [esp], edi",
        "call {decide}",
        "mov esp, ebp",
        "test eax, eax",
        "popad",
        "jnz 2f",
        "test ebx, 0x80080",
        "3:",
        "jmp dword ptr [{continue_at}]",
        "2:",
        "jmp dword ptr [{enter}]",
        decide = sym goes_into_the_box,
        continue_at = sym LEFT_CONTINUE,
        enter = sym ENTER_EXCHANGE,
    )
}

extern "C" fn goes_into_the_box(menu: usize) -> i32 {
    let result = std::panic::catch_unwind(|| {
        if !crate::feature::item_box::is_open() {
            return 0;
        }

        let Some(cursor) = crate::debug::memory::read_i32(menu + OFFSET_CURSOR) else {
            return 0;
        };

        // From the right column, left is a step inside the panel.
        if !(0..crate::game::inventory::BAG_SIZE as i32).contains(&cursor) || cursor % 2 != 0 {
            return 0;
        }

        // Safety: the object the game's own handler is running on, and a field
        // that handler's list of commands writes.
        unsafe { ((menu + OFFSET_COMMANDS) as *mut i32).write_volatile(NO_COMMANDS) };

        if !BY_ARROW.swap(true, Ordering::Relaxed) {
            log_info!("Box: entered with the arrow, from slot {}.", cursor + 1);
        }
        1
    });

    result.unwrap_or(0)
}

/// Stands in for "back to the submenu".
///
/// # Safety
/// Reached only through the jump written over that instruction, with `edi`
/// holding the menu. What follows it plays a sound and falls into the
/// handler's common tail, which reads none of the registers the call here
/// may change; the game's own exit after an exchange makes the same call in
/// the same place.
#[unsafe(naked)]
unsafe extern "C" fn cancel_stub() {
    core::arch::naked_asm!(
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "sub esp, 16",
        "mov [esp], edi",
        "call {decide}",
        "mov esp, ebp",
        "test eax, eax",
        "popad",
        "jnz 2f",
        // The instruction this replaced.
        "mov dword ptr [edi + 0x294], 6",
        "jmp dword ptr [{continue_at}]",
        "2:",
        // What the game does when an exchange is done: 0x005E4440.
        "mov ecx, edi",
        "call dword ptr [{leave}]",
        "mov dword ptr [edi + 0x294], 2",
        "jmp dword ptr [{continue_at}]",
        decide = sym came_by_arrow,
        continue_at = sym SUBMENU_CONTINUE,
        leave = sym LEAVE_EXCHANGE,
    )
}

extern "C" fn came_by_arrow(_menu: usize) -> i32 {
    let result = std::panic::catch_unwind(|| {
        if BY_ARROW.swap(false, Ordering::Relaxed) {
            log_debug!("Box: left with nothing exchanged.");
            return 1;
        }
        0
    });

    result.unwrap_or(0)
}

/// Stands in for the test of "right" in the partner half.
///
/// # Safety
/// Reached only through the jump written over that test, with `edi` holding
/// the menu and `ebx` the directions pressed. The jump that follows the test
/// reads its flags, so the test is made again before going on.
#[unsafe(naked)]
unsafe extern "C" fn right_stub() {
    core::arch::naked_asm!(
        "test ebx, 0x20020",
        "jz 3f",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "sub esp, 16",
        "mov [esp], edi",
        "call {decide}",
        "mov esp, ebp",
        "test eax, eax",
        "popad",
        "jnz 2f",
        "test ebx, 0x20020",
        "3:",
        "jmp dword ptr [{continue_at}]",
        "2:",
        "jmp dword ptr [{cancel}]",
        decide = sym leaves_by_the_right,
        continue_at = sym RIGHT_CONTINUE,
        cancel = sym CANCEL_EXCHANGE,
    )
}

extern "C" fn leaves_by_the_right(menu: usize) -> i32 {
    let result = std::panic::catch_unwind(|| {
        if !BY_ARROW.load(Ordering::Relaxed) || !crate::feature::item_box::is_open() {
            return 0;
        }

        let Some(cursor) = crate::debug::memory::read_i32(menu + OFFSET_PARTNER_CURSOR) else {
            return 0;
        };
        let Ok(cursor) = usize::try_from(cursor) else {
            return 0;
        };

        i32::from(on_the_right_edge(cursor, |slot| {
            crate::feature::item_box::item_in_view(slot).map(|item| item.id)
        }))
    });

    result.unwrap_or(0)
}

/// Whether a press of "right" on visible slot `cursor` has nowhere to go in
/// its row: the right column, or the head of a two-slot item, which fills
/// the row by itself.
fn on_the_right_edge(cursor: usize, id_at: impl Fn(usize) -> Option<i32>) -> bool {
    if cursor >= crate::game::inventory::BAG_SIZE {
        return false;
    }

    cursor % 2 == 1 || id_at(cursor + 1) == Some(SLOT_TWO_FILLER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_column_is_the_edge() {
        let nothing = |_| None;
        assert!(on_the_right_edge(1, nothing));
        assert!(on_the_right_edge(3, nothing));
        assert!(on_the_right_edge(5, nothing));
        assert!(!on_the_right_edge(0, nothing));
        assert!(!on_the_right_edge(4, nothing));
    }

    /// A shotgun on the second row: its head is slot 2 and the filler slot 3.
    #[test]
    fn a_two_slot_item_fills_its_row() {
        let shotgun_row = |slot| match slot {
            2 => Some(6),
            3 => Some(SLOT_TWO_FILLER),
            _ => None,
        };
        assert!(on_the_right_edge(2, shotgun_row));
        assert!(!on_the_right_edge(0, shotgun_row));
    }

    /// Leaving closes the list whose number is there. The arrow opened none,
    /// and the number left from before may be of one that cannot close.
    #[cfg(feature = "itembox")]
    #[test]
    fn the_arrow_leaves_no_list_of_commands_to_be_closed() {
        use crate::feature::item_box;
        use crate::hook::panel::tests::FakeMenu;

        let _turn = crate::store::registry::tests::serial();
        item_box::enable(12);

        for last in 0..=9 {
            let mut menu = FakeMenu::new();
            let object = menu.object();
            let commands = unsafe { object.add(0x32C / 4) };
            let left = |slot| {
                unsafe { object.add(OFFSET_CURSOR / 4).write(slot) };
                goes_into_the_box(object as usize)
            };
            unsafe { commands.write(last) };

            // Without the box, and from the right column, left is the game's.
            assert_eq!(left(0), 0);
            item_box::open_from_typewriter();
            assert_eq!(left(1), 0);
            assert_eq!(unsafe { commands.read() }, last);

            assert_eq!(left(2), 1);
            assert!(unsafe { commands.read() } > 9, "list {last} is still there to be closed");
            assert_eq!(came_by_arrow(object as usize), 1);

            item_box::abandon();
        }

        item_box::switch_off();
    }

    #[test]
    fn a_cursor_out_of_the_panel_is_not_an_edge() {
        assert!(!on_the_right_edge(6, |_| None));
        assert!(!on_the_right_edge(usize::MAX, |_| None));
    }
}
