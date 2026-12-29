//! A moment on the game's own thread, once per frame of play.
//!
//! Some of what the mod does has to happen on the game's thread, between two
//! frames, with no call from the game to hang it on: opening the save screen
//! because a key was pressed, or putting an item back in a bag. The mod's own
//! polling thread cannot do either without racing the game.
//!
//! The moment is the top of the routine that runs the room manager's phases
//! for the frame (`0x0060A230`). The room manager's per-frame routine
//! (`0x00610BB0`) ends in a jump to it whenever the game is not paused. It
//! first applies the phase asked for, if any (`cmp [esi+0x18], -1` at
//! `0x0060A236`), and then calls the current one. Asking for a phase just
//! before that is the state a typewriter leaves for the next frame, one frame
//! sooner; and nothing of the frame has run yet, so no routine of the game is
//! halfway through a bag.
//!
//! The bag accessors used to be that moment. They run every frame only while
//! a partner is in the party: with Rebecca alone at the start of the game
//! nothing asks for a bag while she walks, and whatever waited for one waited
//! until Billy joined.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::log_warn;
use crate::game::play;

/// `push esi; mov esi, ecx; mov eax, [esi+0x18]`: three instructions, six
/// bytes, none relative to where it sits. The jump takes five, so all three
/// move to the stub.
pub const PROLOGUE: [u8; 6] = [0x56, 0x8B, 0xF1, 0x8B, 0x46, 0x18];

/// Where the stub rejoins the routine. Zero until the hook is in.
static CONTINUE: AtomicUsize = AtomicUsize::new(0);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Release);
}

/// Whether the moment comes at all, or the accessors stand in for it.
pub fn is_installed() -> bool {
    CONTINUE.load(Ordering::Acquire) != 0
}

/// Forgets the hook, for when it could not be installed.
pub fn not_installed() {
    CONTINUE.store(0, Ordering::Release);
}

/// What the bag accessors do for whoever waits for this moment when the hook
/// could not be installed.
///
/// Not everything may be done from there. An accessor is asked by a routine
/// of the game that is about to work on a bag and may hold slot numbers from
/// before; only what leaves the bags alone belongs here.
pub fn stand_in() {
    if !is_installed() {
        crate::feature::save_anywhere::run_if_requested();
    }
}

/// Stands in for the start of the routine that runs the room's phases.
///
/// # Safety
/// Reached only through the detour over the first three instructions of that
/// routine, with `ecx` holding the phase stack. Those instructions are
/// re-executed here after the handler, so the pending phase is read after it
/// may have changed. Every register and the flags are put back first.
#[unsafe(naked)]
pub unsafe extern "C" fn frame_stub() {
    core::arch::naked_asm!(
        "pushfd",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        // One argument, and the stack still aligned at the call.
        "sub esp, 12",
        "push ecx",
        "call {handler}",
        "mov esp, ebp",
        "popad",
        "popfd",
        // The three instructions the jump replaced.
        "push esi",
        "mov esi, ecx",
        "mov eax, [esi + 0x18]",
        "jmp dword ptr [{continue_at}]",
        handler = sym on_frame,
        continue_at = sym CONTINUE,
    )
}

extern "C" fn on_frame(phases: usize) {
    use crate::feature::{recovery, save_anywhere};

    // The whole cost on every other frame of the session.
    let (looking, saving) = (recovery::is_due(), save_anywhere::is_wanted());
    let settling = save_anywhere::is_a_ribbon_lent();
    if !looking && !saving && !settling {
        return;
    }

    let outcome = std::panic::catch_unwind(|| {
        // Only the room manager's own stack. The routine has one caller today,
        // but the check costs nothing next to acting on the wrong object.
        if !play::are_the_rooms_phases(phases) {
            return;
        }

        // In this order: the last save is done with before the next one is
        // asked for, and what is given back is then in it.
        if settling {
            save_anywhere::settle_the_ribbon();
        }
        if looking {
            recovery::look();
        }
        if saving {
            save_anywhere::run_if_requested();
        }
    });

    if outcome.is_err() {
        log_warn!("The frame hook panicked.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the stub has to leave behind it: `esi` pushed and then holding
    /// what was in `ecx`, `eax` read from `+0x18`, and everything else as the
    /// game had it.
    #[test]
    fn the_routine_goes_on_as_if_it_had_not_been_touched() {
        /// Plays the rest of the routine: gathers what it was handed.
        #[unsafe(naked)]
        unsafe extern "C" fn rest() {
            core::arch::naked_asm!(
                // `esi` now holds the phase stack; the results go into it.
                "mov [esi], eax",
                "mov [esi + 4], ebx",
                "mov [esi + 8], edx",
                "mov [esi + 12], edi",
                "mov [esi + 16], ecx",
                "pop esi",
                "ret",
            )
        }

        #[unsafe(naked)]
        unsafe extern "C" fn call(_phases: *mut u32) {
            core::arch::naked_asm!(
                "push ebx",
                "push edi",
                "push esi",
                "mov ecx, [esp + 16]",
                "mov ebx, 0x11111111",
                "mov edx, 0x22222222",
                "mov edi, 0x33333333",
                "mov esi, 0x44444444",
                "call {stub}",
                // `esi` must have survived; it is reported through `eax`.
                "mov eax, [esp + 16]",
                "mov [eax + 20], esi",
                "pop esi",
                "pop edi",
                "pop ebx",
                "ret",
                stub = sym frame_stub,
            )
        }

        let before = CONTINUE.swap(rest as unsafe extern "C" fn() as usize, Ordering::SeqCst);
        let mut phases = [0u32; 8];
        phases[6] = 0x5555_5555; // +0x18, the pending phase

        unsafe { call(phases.as_mut_ptr()) };
        CONTINUE.store(before, Ordering::SeqCst);

        let this = phases.as_ptr() as usize as u32;
        assert_eq!(phases[..6], [0x5555_5555, 0x1111_1111, 0x2222_2222, 0x3333_3333, this, 0x4444_4444]);
    }
}
