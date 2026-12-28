//! Whether the player is walking around with nothing else going on.
//!
//! Two things in this mod happen in the middle of play without the player
//! being in a menu for them: opening the save screen on a key, and giving back
//! an item a bug took. Neither may land inside a door, a message or a
//! cutscene, so both ask here first.
//!
//! # The question
//!
//! It is the one the game asks before it puts a message on screen. The routine
//! that does that, `0x0054F620`, is the nearest thing the game has to "is the
//! player free to be asked something". It requires the current phase of the
//! room manager to be 1 (`cmp eax, 1` at `0x0054F7C0`) and then five more
//! things, each skipped when its object does not exist (`0x0054F7C9` to
//! `0x0054F89F`):
//!
//! | Global | Busy when |
//! |---|---|
//! | `0xDCBEB0` | `[[obj+0x24]+0x14] != 8` (through `0x005FC6F0`, `0x005FB230`) |
//! | `0xDCBEB8` | `[obj+0x44]` is neither 5 nor, with `[obj+0x48]`, both `-1` (`0x00551CA0`) |
//! | `0xDCBEA0` | the byte at `[[obj+0x20]+0x280]` is set (`0x005A7670`) |
//! | `0xDCBEBC` | the byte at `[obj+0x678]` is set |
//! | `0xDCBEA4` | bit 10 of `[[obj+0x20]+0xC]` is set |
//!
//! The same six tests are made here, on the same fields, plus two of this
//! mod's own: nothing may already be pending, and the stack of phases must
//! have room, because the routine that pushes a phase writes to it without
//! looking.
//!
//! What each of the five objects is has not been worked out, and it is not
//! established that every scripted sequence trips one of them. What is
//! established is that the game trusts these tests before interrupting the
//! player with a prompt.
//!
//! # The room manager
//!
//! `[0xDCBEB4]`. It keeps a small stack of phases at `+0xB8`: `+0x14` is the
//! current one, `+0x18` the one asked for (`-1` when there is none), `+0x1C`
//! onwards the phases to return to and `+0x3C` how many of those there are.
//!
//! # Held still
//!
//! The scripts have a way of their own to stop the player, which the six tests
//! know nothing about: two bits at `[0xDCBE9C]+0x50`. `anim_stop` and
//! `CharPause` set the first (`0x0057A34D`, `0x0056C7E2`); `PlayerPause`,
//! `EventPhaseIn` and `Demo_Start` set the second (`0x0056C64D`,
//! `0x0056CC82`, `0x00571C9A`). A script that takes an item from the player
//! and then plays the scene of its use holds the player for all of it.
//!
//! Everything here is a guarded read of the game's memory. The answer is only
//! worth something on the game's own thread, where nothing changes between
//! asking and acting on it.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::debug::memory;
use crate::game::addresses::Addresses;

/// The phase in which the game is simply being played.
const PHASE_PLAYING: i32 = 1;
/// What the pending field holds when no phase has been asked for.
const NOTHING_PENDING: i32 = -1;

/// The manager's phase stack, and the fields of it read here.
const PHASES: usize = 0xB8;
const PHASES_CURRENT: usize = 0x14;
const PHASES_PENDING: usize = 0x18;
const PHASES_DEPTH: usize = 0x3C;
/// Phases the stack may already hold when one more is pushed. It has eight
/// slots between `+0x1C` and the depth counter at `+0x3C`, and the routine
/// that pushes does not check; staying this far from the end means a push
/// here can never be the one that runs into the counter.
const DEPTH_LIMIT: i32 = 3;

/// Where the room manager keeps the room being played: a pointer at `+0x20`
/// to the room's record, whose number is at `+0xC` (`mov eax, [edi+0x20];
/// push dword ptr [eax+0xC]` at `0x0060D4F4`, and the same at `0x0060DC25`).
const ROOM_RECORD: usize = 0x20;
const ROOM_NUMBER: usize = 0xC;

/// The word in the game's data where a script says who may not move.
#[cfg(any(feature = "expanded", feature = "itembox"))]
const HELD: usize = 0x50;
/// Everybody, and the player.
#[cfg(any(feature = "expanded", feature = "itembox"))]
const HELD_BITS: i32 = 0b11;

static ROOM_MANAGER: AtomicUsize = AtomicUsize::new(0);
static GAME_DATA: AtomicUsize = AtomicUsize::new(0);
static PROMPT_GUARDS: [AtomicUsize; 5] = [
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
];

/// Records where to look. Until this is called every answer is "no".
pub fn set_addresses(addresses: &Addresses) {
    ROOM_MANAGER.store(addresses.room_manager, Ordering::Relaxed);
    GAME_DATA.store(addresses.game_data_holder, Ordering::Relaxed);
    for (slot, address) in PROMPT_GUARDS.iter().zip(addresses.prompt_guards) {
        slot.store(address, Ordering::Relaxed);
    }
}

/// Whether `phases` is the room manager's own stack of phases.
///
/// Wrapping: the pointer is the game's, and a plain add could panic in a debug
/// build.
pub fn are_the_rooms_phases(phases: usize) -> bool {
    room_manager().is_some_and(|manager| manager.wrapping_add(PHASES) == phases)
}

/// The number of the room being played, as the room manager has it.
pub fn current_room() -> Option<i32> {
    let record = pointer_at(room_manager()? + ROOM_RECORD)?;
    memory::read_i32(record + ROOM_NUMBER)
}

/// Whether a script is holding the player still. Not knowing counts as yes.
#[cfg(any(feature = "expanded", feature = "itembox"))]
pub fn is_held_still() -> bool {
    pointer_at(GAME_DATA.load(Ordering::Relaxed))
        .and_then(|data| memory::read_i32(data + HELD))
        .is_none_or(|word| word & HELD_BITS != 0)
}

/// Reads what the game's own tests read, and answers with the room manager
/// when every one of them would let a prompt through; otherwise with what
/// stood in the way, in words for the log.
pub fn at_rest() -> Result<usize, String> {
    let manager = room_manager().ok_or_else(|| "the game has no room manager yet".to_string())?;

    let phases = manager + PHASES;
    let (Some(current), Some(pending), Some(depth)) = (
        memory::read_i32(phases + PHASES_CURRENT),
        memory::read_i32(phases + PHASES_PENDING),
        memory::read_i32(phases + PHASES_DEPTH),
    ) else {
        return Err("the room manager could not be read".to_string());
    };

    if let Some(why) = phases_refuse(current, pending, depth) {
        return Err(format!("{why} (phase {current}, pending {pending}, depth {depth})"));
    }

    let guards = read_guards().ok_or_else(|| "the game's own state could not be read".to_string())?;
    if let Some(which) = guards.busy() {
        return Err(format!("the game is busy ({which})"));
    }

    Ok(manager)
}

fn room_manager() -> Option<usize> {
    pointer_at(ROOM_MANAGER.load(Ordering::Relaxed))
}

/// Why the phase stack says no, if it does.
fn phases_refuse(current: i32, pending: i32, depth: i32) -> Option<&'static str> {
    if pending != NOTHING_PENDING {
        return Some("another screen is already on its way");
    }
    if current != PHASE_PLAYING {
        return Some("the game is not in play");
    }
    if !(0..=DEPTH_LIMIT).contains(&depth) {
        return Some("the game's stack of screens is not where it is expected");
    }
    None
}

/// The fields the game looks at before it interrupts the player, as read.
/// `None` for an object that does not exist, which the game skips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Guards {
    /// `[[0xDCBEB0]+0x24]+0x14`.
    message_state: Option<i32>,
    /// `[0xDCBEB8]+0x44` and `+0x48`.
    transition: Option<(i32, i32)>,
    /// The byte at `[[0xDCBEA0]+0x20]+0x280`.
    flag_a: Option<u8>,
    /// The byte at `[0xDCBEBC]+0x678`.
    flag_b: Option<u8>,
    /// `[[0xDCBEA4]+0x20]+0xC`.
    flags_c: Option<i32>,
}

impl Guards {
    /// Which of the game's five tests says no, if any.
    fn busy(&self) -> Option<&'static str> {
        const MESSAGE_IDLE: i32 = 8;
        const TRANSITION_IDLE: i32 = 5;

        if self.message_state.is_some_and(|state| state != MESSAGE_IDLE) {
            return Some("test 1, 0xDCBEB0");
        }

        if let Some((state, next)) = self.transition {
            let idle = state == TRANSITION_IDLE || (state == -1 && next == -1);
            if !idle {
                return Some("test 2, 0xDCBEB8");
            }
        }

        if self.flag_a.is_some_and(|flag| flag != 0) {
            return Some("test 3, 0xDCBEA0");
        }

        if self.flag_b.is_some_and(|flag| flag != 0) {
            return Some("test 4, 0xDCBEBC");
        }

        if self.flags_c.is_some_and(|flags| (flags >> 10) & 1 != 0) {
            return Some("test 5, 0xDCBEA4");
        }

        None
    }
}

/// Reads the five. `None` when an object exists but a field of it cannot be
/// read, which is treated as busy by the caller: better not to act than to
/// act on a guess.
fn read_guards() -> Option<Guards> {
    let global = |index: usize| PROMPT_GUARDS[index].load(Ordering::Relaxed);
    let mut guards = Guards::default();

    if let Some(object) = pointer_at(global(0)) {
        // The game asserts that this inner pointer is there; if it is not,
        // nothing about this object can be trusted.
        let inner = pointer_at(object + 0x24)?;
        guards.message_state = Some(memory::read_i32(inner + 0x14)?);
    }

    if let Some(object) = pointer_at(global(1)) {
        guards.transition = Some((memory::read_i32(object + 0x44)?, memory::read_i32(object + 0x48)?));
    }

    if let Some(object) = pointer_at(global(2)) {
        let inner = pointer_at(object + 0x20)?;
        guards.flag_a = Some(memory::read_u8(inner + 0x280)?);
    }

    if let Some(object) = pointer_at(global(3)) {
        guards.flag_b = Some(memory::read_u8(object + 0x678)?);
    }

    if let Some(object) = pointer_at(global(4)) {
        let inner = pointer_at(object + 0x20)?;
        guards.flags_c = Some(memory::read_i32(inner + 0xC)?);
    }

    Some(guards)
}

/// The pointer stored at `address`, if it can be read and is not null.
pub fn pointer_at(address: usize) -> Option<usize> {
    if address == 0 {
        return None;
    }
    memory::read_i32(address)
        .map(|value| value as u32 as usize)
        .filter(|pointer| *pointer != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything at rest, as the game has it while the player walks around.
    fn idle() -> Guards {
        Guards {
            message_state: Some(8),
            transition: Some((5, 0)),
            flag_a: Some(0),
            flag_b: Some(0),
            flags_c: Some(0),
        }
    }

    #[test]
    fn only_a_game_being_played_is_at_rest() {
        assert_eq!(phases_refuse(PHASE_PLAYING, NOTHING_PENDING, 0), None);

        // A message, a door, the inventory, the save screen itself.
        for phase in [0, 2, 4, 5, 6, 9, 0xE] {
            assert!(phases_refuse(phase, NOTHING_PENDING, 0).is_some(), "phase {phase}");
        }
    }

    /// The player pressed the key on the frame the inventory was opening.
    #[test]
    fn a_phase_already_asked_for_is_not_piled_onto() {
        assert!(phases_refuse(PHASE_PLAYING, 5, 0).is_some());
        assert!(phases_refuse(PHASE_PLAYING, 6, 0).is_some());
    }

    /// The routine that pushes a phase does not check for room.
    #[test]
    fn a_stack_near_its_end_or_out_of_range_is_left_alone() {
        assert_eq!(phases_refuse(PHASE_PLAYING, NOTHING_PENDING, DEPTH_LIMIT), None);
        assert!(phases_refuse(PHASE_PLAYING, NOTHING_PENDING, DEPTH_LIMIT + 1).is_some());
        assert!(phases_refuse(PHASE_PLAYING, NOTHING_PENDING, 8).is_some());
        assert!(phases_refuse(PHASE_PLAYING, NOTHING_PENDING, -1).is_some());
    }

    #[test]
    fn at_rest_none_of_the_games_tests_says_no() {
        assert_eq!(idle().busy(), None);

        // An object the game does not have is a test the game skips.
        assert_eq!(Guards::default().busy(), None);
    }

    /// Each of the five, one at a time, as `0x0054F7C9..0x0054F89F` reads them.
    #[test]
    fn each_of_the_games_tests_can_say_no_on_its_own() {
        let cases = [
            (Guards { message_state: Some(3), ..idle() }, "0xDCBEB0"),
            (Guards { transition: Some((2, 0)), ..idle() }, "0xDCBEB8"),
            (Guards { transition: Some((-1, 4)), ..idle() }, "0xDCBEB8"),
            (Guards { flag_a: Some(1), ..idle() }, "0xDCBEA0"),
            (Guards { flag_b: Some(1), ..idle() }, "0xDCBEBC"),
            (Guards { flags_c: Some(1 << 10), ..idle() }, "0xDCBEA4"),
        ];

        for (guards, global) in cases {
            let which = guards.busy().unwrap_or_else(|| panic!("{guards:?} should be busy"));
            assert!(which.contains(global), "{which} for {guards:?}");
        }
    }

    /// The second test has two ways of being idle, straight from `0x00551CA0`.
    #[test]
    fn the_transition_is_idle_at_five_or_with_nothing_set() {
        assert_eq!(Guards { transition: Some((5, 9)), ..idle() }.busy(), None);
        assert_eq!(Guards { transition: Some((-1, -1)), ..idle() }.busy(), None);
        assert!(Guards { transition: Some((0, -1)), ..idle() }.busy().is_some());
    }

    /// Only bit 10 of that word is looked at.
    #[test]
    fn other_bits_of_the_fifth_word_do_not_count() {
        assert_eq!(Guards { flags_c: Some(!(1 << 10)), ..idle() }.busy(), None);
    }

    #[cfg(any(feature = "expanded", feature = "itembox"))]
    #[test]
    fn a_script_holds_the_player_with_either_of_two_bits() {
        let mut data = [0i32; HELD / 4 + 1];
        let mut ask = |word: i32| {
            data[HELD / 4] = word;
            let holder = data.as_ptr() as i32;
            GAME_DATA.store(std::ptr::addr_of!(holder) as usize, Ordering::Relaxed);
            is_held_still()
        };

        assert!(!ask(0));
        assert!(ask(1) && ask(2) && ask(3));
        assert!(!ask(!HELD_BITS));

        GAME_DATA.store(0, Ordering::Relaxed);
        assert!(is_held_still());
    }
}
