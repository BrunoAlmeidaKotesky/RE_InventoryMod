//! Saving without a typewriter.
//!
//! # What the game does to save
//!
//! Two places in the game open the save screen, and they do the same two
//! things. The typewriter, once the player has answered yes:
//!
//! ```asm
//! 0x0057AE0C  call 0x00405120          ; the object at [0xDCC018]
//! 0x0057AE1B  mov  [eax+0x28], bl      ; a byte the script passed in
//! 0x0057AE22  push 6
//! 0x0057AE25  call 0x00402500          ; the room manager, [0xDCBEB4]
//! 0x0057AE36  call 0x00610E00          ; set_room_phase
//! ```
//!
//! and the save offered when the game is finished (`0x0057F519`), which writes
//! `0x0C` to the same byte and pushes the same phase. Nothing else stands
//! between the question and the screen; the ink ribbon is taken by the
//! typewriter's own script before it gets here.
//!
//! `set_room_phase` only records a request, on the room manager's stack of
//! phases (see `game::play`). The save screen is phase 6, and when it closes
//! the manager goes back to whatever was current before.
//!
//! So saving anywhere is those two writes, made when the player asks.
//!
//! # When it is allowed
//!
//! When the game itself would put a message on screen, which is what
//! `game::play::at_rest` answers. A typewriter's question is exactly such a
//! message.
//!
//! That is only half of what the typewriter does. Once touched it still says
//! no while a countdown is running, and it cannot be touched at all by a
//! player who is held by a script, hurt, climbing or dying. A key can be
//! pressed in all of those, so `game::play::fit_to_be_saved` asks about them.
//! Without it the train's brakes came back without their three and a half
//! minutes, and a save made in the second between the last bite and the
//! "You died" came back as a player with no life left.
//!
//! # The byte
//!
//! `[0xDCC018]+0x28` is written into the slot at `+4` and is what the save
//! list labels the entry with; each typewriter's script passes its own value.
//! Loading does not put it back, so after a load it holds whatever this
//! session's last typewriter left there, or zero. The game never sees that,
//! because it never saves without a typewriter setting it first.
//!
//! The labels are the names of the rooms that have a typewriter, thirteen of
//! them in `message_savepoint`; the game has no name for any other room. So a
//! save made anywhere is labelled with the save room the player is in, or
//! failing that the last one they were in: `SAVE_ROOMS` lists which rooms
//! those are, read out of every room's script, and the room the player is in
//! is watched as it changes. Until the player has been in one, the label is
//! that of the slot they loaded. The game compares the live byte against
//! `0x0C` and nothing else, so the label is all this affects.
//!
//! # Which thread, and when
//!
//! The key is read on the mod's polling thread, which only raises a flag. The
//! writes are made on the game's own thread, in the moment `hook::frame`
//! provides; writing the phase stack from any other thread would race the
//! game's use of it. The bag accessors still carry the request when the frame
//! hook could not be installed.
//!
//! A request that cannot be honoured at once is tried again on each frame
//! until it is a second old, so one made on the last frame of a door still
//! opens the screen when the door is done.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::config::key_name;
use crate::core::logging::{log_debug, log_info, log_warn};
use crate::debug::memory;
use crate::game::addresses::Addresses;
use crate::game::call::thiscall1;
use crate::game::play;

/// The save screen.
const PHASE_SAVING: usize = 6;

/// The byte the save list labels an entry with.
const LABEL: usize = 0x28;
/// What the game writes there for the save offered when it is finished.
const LABEL_GAME_FINISHED: u8 = 0x0C;
/// The label of the area a new game starts in, for when nothing better is
/// known: a save made on the train carries it.
const LABEL_FIRST_AREA: u8 = 1;

/// Every room with a typewriter, and the label its script passes.
///
/// Read out of the `event\<room>` script in each `arc\scene\<room>.arc`:
/// `save_point` is command 81 with one byte of argument, and the reader takes
/// commands as big-endian words, so a typewriter is `00 51 <label>`. Room
/// numbers are the game's own, stages laid end to end (`tr` from 0, `sh` from
/// 36, `dm` from 86, `ch` from 99, `bt` from 132, `pl` from 141; the table at
/// `0x00DB0B70`). Several rooms exist in more than one version with the same
/// script, and each version is listed.
///
/// Checked against saves: one made at the Cabin typewriter carries room 4
/// and label 1, one made in the Observation Room carries room 89 and label 4.
const SAVE_ROOMS: [(i32, u8); 22] = [
    (4, 1),    // tr04  Cabin
    (28, 1),   // tr1c
    (36, 2),   // sh00  Hall
    (46, 2),   // sh0a
    (77, 2),   // sh29
    (47, 3),   // sh0b  Conference Room
    (70, 3),   // sh22
    (71, 3),   // sh23
    (72, 3),   // sh24
    (89, 4),   // dm03  Observation Room
    (114, 5),  // ch0f  Church
    (104, 6),  // ch05  Machine Room
    (122, 6),  // ch17
    (123, 6),  // ch18
    (124, 6),  // ch19
    (112, 7),  // ch0d  Library
    (136, 8),  // bt04  Panel Room
    (142, 9),  // pl01  Control Room
    (167, 9),  // pl1a
    (148, 10), // pl07  Lodgings
    (173, 11), // pl20  Storage
    (91, 13),  // dm05  Basement 2F
];

/// How long a request is kept trying. The accessor that carries it out runs
/// while the game is being played; a request still unanswered after this was
/// made when the game was not in a state to be saved in.
const FRESH: Duration = Duration::from_secs(1);
/// After opening the screen, further requests are ignored for this long, so
/// a second press while the screen is coming up does not queue another.
const COOLDOWN: Duration = Duration::from_secs(3);

static ENABLED: AtomicBool = AtomicBool::new(false);
static KEY: AtomicI32 = AtomicI32::new(0);

static LABEL_HOLDER: AtomicUsize = AtomicUsize::new(0);
static SET_ROOM_PHASE: AtomicUsize = AtomicUsize::new(0);

/// Raised by the polling thread, taken down by the game's.
static WANTED: AtomicBool = AtomicBool::new(false);
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
static OPENED: Mutex<Option<Instant>> = Mutex::new(None);
/// Why the request in hand has not been honoured yet, for the log.
static LAST_REFUSAL: Mutex<Option<String>> = Mutex::new(None);

/// The label of the save room the player was last in, or zero when unknown.
static REMEMBERED: AtomicU8 = AtomicU8::new(0);
/// The room the player was in at the last look, to act only on a change.
static LAST_ROOM: AtomicI32 = AtomicI32::new(-1);

/// Refusals written to the log before going quiet.
static REFUSALS: AtomicUsize = AtomicUsize::new(0);
const REFUSAL_LIMIT: usize = 20;

/// Switches the feature on. `key` is the virtual-key code that asks for it.
///
/// # Safety
/// The addresses must belong to the build actually running, and its code
/// section must be decrypted.
pub unsafe fn enable(addresses: &Addresses, key: i32) {
    LABEL_HOLDER.store(addresses.save_label_holder, Ordering::Relaxed);
    SET_ROOM_PHASE.store(addresses.set_room_phase, Ordering::Relaxed);
    KEY.store(key, Ordering::Relaxed);
    ENABLED.store(true, Ordering::Relaxed);

    log_info!(
        "Save anywhere: {} on the keyboard, or both sticks clicked together.",
        key_name(key)
    );
}

/// The key that asks for a save, while the feature is on.
pub fn key() -> Option<i32> {
    ENABLED.load(Ordering::Relaxed).then(|| KEY.load(Ordering::Relaxed))
}

/// Asks for the save screen. Called from the polling thread.
pub fn request() {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }

    if let Ok(mut asked) = ASKED.lock() {
        *asked = Some(Instant::now());
    }
    if let Ok(mut refusal) = LAST_REFUSAL.lock() {
        *refusal = None;
    }
    WANTED.store(true, Ordering::Release);

    // One line per press. If no answer follows it in the log, no accessor ran
    // to carry the request out, which is worth knowing on its own.
    log_debug!("Save anywhere: asked for.");
}

/// Notes the label of the slot just loaded, or of the save just made.
pub fn remember_label(label: u8) {
    if is_area_label(label) {
        REMEMBERED.store(label, Ordering::Relaxed);
    }
}

/// Forgets it: a new game, or a load about to say where the player is.
pub fn forget_label() {
    REMEMBERED.store(0, Ordering::Relaxed);
}

/// Notes the room the player is in, and remembers its label if it is a save
/// room. Called from the polling thread; only guarded reads.
pub fn watch_room() {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }

    let Some(room) = play::current_room() else { return };
    if LAST_ROOM.swap(room, Ordering::Relaxed) == room {
        return;
    }

    match label_of_room(room) {
        Some(label) => {
            REMEMBERED.store(label, Ordering::Relaxed);
            log_info!("Save anywhere: room {room} is a save room; saves from here on carry label {label}.");
        }
        None => log_debug!("Save anywhere: now in room {room}."),
    }
}

/// The label of a room's typewriter, if the room has one.
fn label_of_room(room: i32) -> Option<u8> {
    SAVE_ROOMS
        .iter()
        .find(|(number, _)| *number == room)
        .map(|(_, label)| *label)
}

/// The label the game would write into a save made right now.
pub fn live_label() -> Option<u8> {
    let holder = play::pointer_at(LABEL_HOLDER.load(Ordering::Relaxed))?;
    memory::read_u8(holder + LABEL)
}

/// Whether a request is waiting to be carried out.
pub fn is_wanted() -> bool {
    WANTED.load(Ordering::Acquire)
}

/// Opens the save screen if it was asked for and the game allows it. Only on
/// the game's own thread; see `hook::frame`.
pub fn run_if_requested() {
    if is_wanted() {
        run();
    }
}

/// Carries out a request, on the game's own thread.
fn run() {
    let _ = std::panic::catch_unwind(|| {
        let now = Instant::now();

        let asked = ASKED.lock().ok().and_then(|asked| *asked);
        let fresh = asked.is_some_and(|asked| now.duration_since(asked) <= FRESH);
        if !fresh {
            WANTED.store(false, Ordering::Release);
            let why = LAST_REFUSAL
                .lock()
                .ok()
                .and_then(|mut refusal| refusal.take())
                .unwrap_or_else(|| "nothing was there to answer in time".to_string());
            report_refusal(&why);
            return;
        }

        let cooling = OPENED
            .lock()
            .ok()
            .and_then(|opened| *opened)
            .is_some_and(|opened| now.duration_since(opened) < COOLDOWN);
        if cooling {
            WANTED.store(false, Ordering::Release);
            return;
        }

        let allowed = play::at_rest().and_then(|manager| {
            play::fit_to_be_saved()?;
            Ok(manager)
        });
        let manager = match allowed {
            Ok(manager) => manager,
            Err(why) => {
                // Left wanted: the next accessor call looks again, until the
                // request is a second old.
                if let Ok(mut refusal) = LAST_REFUSAL.lock() {
                    *refusal = Some(why);
                }
                return;
            }
        };

        WANTED.store(false, Ordering::Release);
        write_label();

        // Safety: the manager was read from the game's own global a moment
        // ago on this thread, and the routine only writes its phase stack,
        // which was just checked to have room.
        unsafe { thiscall1(SET_ROOM_PHASE.load(Ordering::Relaxed), manager, PHASE_SAVING) };

        if let Ok(mut opened) = OPENED.lock() {
            *opened = Some(now);
        }
        log_info!("Save anywhere: the save screen was asked for.");
    });
}

/// Puts the label of the player's last known area where the save reads it.
fn write_label() {
    let Some(holder) = play::pointer_at(LABEL_HOLDER.load(Ordering::Relaxed)) else {
        log_warn!("Save anywhere: no label holder; the entry keeps whatever label the game has.");
        return;
    };

    let Some(live) = memory::read_u8(holder + LABEL) else {
        return;
    };

    // The room the player is standing in settles it when it is a save room;
    // otherwise the last one they were in.
    let room = play::current_room();
    let known = room
        .and_then(label_of_room)
        .unwrap_or_else(|| REMEMBERED.load(Ordering::Relaxed));

    let Some(label) = label_to_write(live, known) else {
        log_debug!("Save anywhere: in room {room:?}, label stays {live}.");
        return;
    };

    // Safety: the byte was just read through a guarded read, so the page is
    // mapped, and this is the game's thread writing a field the game's own
    // typewriter writes the same way.
    unsafe { ((holder + LABEL) as *mut u8).write_volatile(label) };
    log_debug!("Save anywhere: in room {room:?}, label {live} replaced with {label}.");
}

/// The label to put in place of `live`, or `None` to leave it alone.
fn label_to_write(live: u8, remembered: u8) -> Option<u8> {
    // The game is in the middle of its own end-of-game save. Not ours to touch.
    if live == LABEL_GAME_FINISHED {
        return None;
    }

    let wanted = if is_area_label(remembered) {
        remembered
    } else if is_area_label(live) {
        live
    } else {
        LABEL_FIRST_AREA
    };

    (wanted != live).then_some(wanted)
}

/// A label a typewriter could have written: the thirteen names, without the
/// one the end of the game uses.
fn is_area_label(label: u8) -> bool {
    matches!(label, 1..=11 | 13)
}

fn report_refusal(why: &str) {
    let seen = REFUSALS.fetch_add(1, Ordering::Relaxed);
    if seen < REFUSAL_LIMIT {
        log_info!("Save anywhere: not now; {why}.");
    } else if seen == REFUSAL_LIMIT {
        log_debug!("Save anywhere: logged {REFUSAL_LIMIT} refusals, staying quiet from here.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_is_where_the_player_last_was() {
        // Loaded a save from area 4; the live byte is zero after a load.
        assert_eq!(label_to_write(0, 4), Some(4));
        // Or still holds an earlier typewriter's area.
        assert_eq!(label_to_write(1, 4), Some(4));
        // Already right: nothing to write.
        assert_eq!(label_to_write(4, 4), None);
    }

    #[test]
    fn with_nothing_remembered_the_live_label_stands_if_it_is_one() {
        assert_eq!(label_to_write(3, 0), None);
        // A new game, saved before any typewriter: the area it starts in.
        assert_eq!(label_to_write(0, 0), Some(LABEL_FIRST_AREA));
    }

    #[test]
    fn the_end_of_game_label_is_never_replaced_or_remembered() {
        assert_eq!(label_to_write(LABEL_GAME_FINISHED, 4), None);
        assert_eq!(label_to_write(LABEL_GAME_FINISHED, 0), None);

        assert!(!is_area_label(LABEL_GAME_FINISHED));
        assert!(!is_area_label(0));
        assert!(!is_area_label(14));
        assert!(is_area_label(1));
        assert!(is_area_label(0x0B));
        // "Basement 2F" comes after the end-of-game label in the list.
        assert!(is_area_label(13));
    }

    /// The two saves at hand: the Cabin typewriter's room and the
    /// Observation Room's, with the labels those saves carry.
    #[test]
    fn the_rooms_of_known_saves_have_the_labels_those_saves_carry() {
        assert_eq!(label_of_room(4), Some(1));
        assert_eq!(label_of_room(89), Some(4));

        // The room next door, where a save was made with the key.
        assert_eq!(label_of_room(86), None);
        assert_eq!(label_of_room(-1), None);
    }

    #[test]
    fn every_listed_room_is_listed_once_with_a_label_a_typewriter_writes() {
        for (index, (room, label)) in SAVE_ROOMS.iter().enumerate() {
            assert!(is_area_label(*label), "room {room} has label {label}");
            assert!((0..175).contains(room), "room {room} is not a playable room");
            assert!(
                SAVE_ROOMS[..index].iter().all(|(other, _)| other != room),
                "room {room} is listed twice"
            );
        }

        // Twelve names in use: thirteen in the list, less the end-of-game one.
        let mut labels: Vec<u8> = SAVE_ROOMS.iter().map(|(_, label)| *label).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13]);
    }
}
