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
//! between the question and the screen. The typewriter asks for an ink ribbon
//! before it gets here, and the screen itself does not.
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
//! # The ink ribbon
//!
//! A save made with the key costs none. The game would take one all the same:
//! whoever asked for the screen, it takes a ribbon from the played character,
//! if they carry any, and it does so in two places.
//!
//! - When the screen ends with a save made (`0x0060BAF9` looks for it,
//!   `0x0060BB30` takes it).
//! - Every time that save is loaded (`0x0060F1B9`, `0x0060F1FD`). It was
//!   written with the ribbon still in the bag, so the game settles it then.
//!
//! So the bag holds one ribbon more while the screen is up, and that is the
//! one the game takes. It is in the save as well, and is the one taken from
//! there on each load, with this mod or without it: nothing has to remember how
//! a save was made, and neither of the two places is patched. A screen closed
//! without saving takes nothing, and then the extra one is taken back on the
//! first frame of play, before the game has looked at any button.
//!
//! With no ribbon in the bag the game takes nothing and nothing is added. A
//! typewriter goes on costing what it always has.
//!
//! `SaveNeedsRibbon=1` is for players who want the key to cost what a
//! typewriter does. Then nothing is added, so the one the game takes is the
//! player's own, and with none in the bag the screen does not open: the
//! typewriter asks the same question of the same bag (`0x0057AD33`).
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

use crate::core::config::{key_name, SaveAnywhereConfig};
use crate::core::logging::{log_debug, log_info, log_warn};
use crate::debug::memory;
use crate::game::addresses::Addresses;
use crate::game::call::thiscall1;
use crate::game::inventory::{Bag, Item};
use crate::game::play;
use crate::hook::{accessor, frame};
use crate::store::registry;
use crate::store::window::Window;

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

/// The ink ribbon.
const RIBBON: i32 = 55;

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

/// How many ribbons the player had when the screen was asked for, while their
/// bag holds one more than that. `NOTHING_LENT` the rest of the time.
static RIBBONS_HAD: AtomicI32 = AtomicI32::new(NOTHING_LENT);
const NOTHING_LENT: i32 = -1;

/// Whether the key costs a ribbon, as a typewriter does.
static NEEDS_RIBBON: AtomicBool = AtomicBool::new(false);

/// Refusals written to the log before going quiet.
static REFUSALS: AtomicUsize = AtomicUsize::new(0);
const REFUSAL_LIMIT: usize = 20;

/// Switches the feature on.
///
/// # Safety
/// The addresses must belong to the build actually running, and its code
/// section must be decrypted.
pub unsafe fn enable(addresses: &Addresses, config: &SaveAnywhereConfig) {
    LABEL_HOLDER.store(addresses.save_label_holder, Ordering::Relaxed);
    SET_ROOM_PHASE.store(addresses.set_room_phase, Ordering::Relaxed);
    KEY.store(config.key, Ordering::Relaxed);
    ask_for_a_ribbon(config.needs_ribbon);
    ENABLED.store(true, Ordering::Relaxed);

    log_info!(
        "Save anywhere: {} on the keyboard, or both sticks clicked together. {}",
        key_name(config.key),
        if config.needs_ribbon { "It takes one ink ribbon." } else { "It takes no ink ribbon." }
    );
}

/// Sets whether the key costs a ribbon.
pub(crate) fn ask_for_a_ribbon(needed: bool) {
    NEEDS_RIBBON.store(needed, Ordering::Relaxed);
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

/// Forgets the game that was being played: a new one begins, or a load is
/// about to say where the player is and what they carry.
pub fn forget() {
    REMEMBERED.store(0, Ordering::Relaxed);
    RIBBONS_HAD.store(NOTHING_LENT, Ordering::Relaxed);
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
            if NEEDS_RIBBON.load(Ordering::Relaxed) {
                can_pay(accessor::view_of_played())?;
            }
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
        lend_a_ribbon();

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

/// Whether there is a ribbon for the game to take, given the bag it is handed
/// for the played character, and if not, why, in words for the log.
pub(crate) fn can_pay(played: Option<*mut Bag>) -> Result<(), &'static str> {
    match played.and_then(|view| registry::with_view(view, |window| window.store().total_count(RIBBON))) {
        Some(count) if count > 0 => Ok(()),
        Some(_) => Err("the player has no ink ribbon, and SaveNeedsRibbon=1 asks for one"),
        None => Err("the bag could not be reached to look for an ink ribbon"),
    }
}

/// Gives the played character one ribbon more for the game to take, if they
/// carry any.
fn lend_a_ribbon() {
    // From an accessor there would be no good moment to take it back in: a
    // routine of the game is about to work on the bag. The save then costs a
    // ribbon, as it does at a typewriter.
    if frame::is_installed() {
        lend_to(accessor::view_of_played());
    }
}

/// The same, given the bag the game is handed for that character.
pub(crate) fn lend_to(played: Option<*mut Bag>) {
    if NEEDS_RIBBON.load(Ordering::Relaxed) {
        log_debug!("Save anywhere: the game takes one of the player's ribbons for this.");
        return;
    }

    match played.and_then(|view| registry::with_view(view, lend)).flatten() {
        Some(had) => {
            RIBBONS_HAD.store(had, Ordering::Relaxed);
            log_debug!("Save anywhere: the player has {had} ribbon(s); one more is there for the game to take.");
        }
        None => log_debug!("Save anywhere: no ribbon in the bag, so none for the game to take."),
    }
}

/// Whether the bag holds a ribbon that is not the player's.
pub fn is_a_ribbon_lent() -> bool {
    RIBBONS_HAD.load(Ordering::Relaxed) != NOTHING_LENT
}

/// Once the save screen is gone, takes the extra ribbon back if the game did
/// not. Only on the game's own thread, before anything of the frame has run;
/// see `hook::frame`.
pub fn settle_the_ribbon() {
    if play::no_screen_is_up() {
        settle_with(accessor::view_of_played());
    }
}

/// The same, given the bag the game is handed for that character.
pub(crate) fn settle_with(played: Option<*mut Bag>) {
    let had = RIBBONS_HAD.swap(NOTHING_LENT, Ordering::Relaxed);
    if had == NOTHING_LENT {
        return;
    }

    match played.and_then(|view| registry::with_view(view, |window| take_back(window, had))) {
        Some(true) => log_info!("Save anywhere: closed without saving. The player still has {had} ribbon(s)."),
        Some(false) => log_info!("Save anywhere: saved. It cost no ribbon; the player still has {had}."),
        None => log_warn!("Save anywhere: the bag could not be reached; it may have one ribbon more than it should."),
    }
}

/// Adds one to the pile the game is going to take from, and answers how many
/// ribbons there were in all. `None` with no ribbon, and nothing changes.
fn lend(window: &mut Window) -> Option<i32> {
    let had = i32::try_from(window.store().total_count(RIBBON)).ok()?;
    let pile = pile_of_at_least(window, 1)?;
    add_to(window, pile, 1);
    Some(had)
}

/// Takes one ribbon away if there are more than the player had, and answers
/// whether there were.
///
/// Never more than the one that was lent, and never the last of a pile: the one
/// it was added to has at least two in it for as long as nobody took it.
fn take_back(window: &mut Window, had: i32) -> bool {
    if window.store().total_count(RIBBON) <= i64::from(had) {
        return false;
    }
    let Some(pile) = pile_of_at_least(window, 2) else {
        return false;
    };
    add_to(window, pile, -1);
    true
}

/// The first pile of so many ribbons, in the order the game comes across them:
/// the slots it can see, and then the store from the top (`hook::search`).
fn pile_of_at_least(window: &Window, count: i32) -> Option<usize> {
    let piles = || {
        let items = window.store().as_slice().iter().enumerate();
        items.filter(|(_, item)| item.id == RIBBON && item.count >= count).map(|(index, _)| index)
    };
    piles().find(|&index| window.visible_slot(index).is_some()).or_else(|| piles().next())
}

fn add_to(window: &mut Window, pile: usize, change: i32) {
    if let Some(item) = window.store().get(pile) {
        window.store_mut().set(pile, Item { count: item.count + change, ..item });
    }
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

    /// Twelve slots with these ribbons in them, looked at from `position`.
    fn bag_with(piles: &[(usize, i32)], position: usize) -> Window {
        let mut items = vec![Item { id: 40, count: 1 }; 12];
        for &(at, count) in piles {
            items[at] = Item { id: RIBBON, count };
        }
        Window::with_items(12, &items, position)
    }

    fn ribbons_at(window: &Window, pile: usize) -> Option<i32> {
        window.store().get(pile).filter(|item| item.id == RIBBON).map(|item| item.count)
    }

    /// The game looks at the six it is shown, and the pages are only gone
    /// through when there is none among those.
    #[test]
    fn the_extra_ribbon_goes_where_the_game_takes_one_from() {
        for (position, piles, pile) in [
            (0, &[(3, 2)][..], 3),
            (0, &[(9, 2)][..], 9),
            (0, &[(3, 2), (9, 5)][..], 3),
            (6, &[(3, 2), (9, 5)][..], 9),
            (0, &[(8, 1), (10, 5)][..], 8),
        ] {
            let mut window = bag_with(piles, position);
            let had = window.store().total_count(RIBBON);
            let in_pile = ribbons_at(&window, pile).unwrap();

            assert_eq!(lend(&mut window).map(i64::from), Some(had), "{piles:?} from {position}");
            assert_eq!(ribbons_at(&window, pile), Some(in_pile + 1), "{piles:?} from {position}");
            assert_eq!(window.store().total_count(RIBBON), had + 1);
        }
    }

    #[test]
    fn with_no_ribbon_there_is_none_to_add_to() {
        let mut window = bag_with(&[], 0);
        let before = window.store().clone();

        assert_eq!(lend(&mut window), None);
        assert_eq!(*window.store(), before);
    }

    #[test]
    fn a_screen_closed_without_saving_leaves_the_bag_as_it_was() {
        for piles in [&[(3, 1)][..], &[(9, 1)], &[(3, 1), (9, 1)], &[(3, 7), (4, 1)]] {
            let mut window = bag_with(piles, 0);
            let before = window.store().clone();

            let had = lend(&mut window).unwrap();
            assert!(take_back(&mut window, had), "{piles:?}");
            assert_eq!(*window.store(), before, "{piles:?}");
        }
    }

    /// The game took one, from whichever pile. There is nothing to take back,
    /// and a pile of one is never emptied over it.
    #[test]
    fn after_a_save_nothing_more_is_taken() {
        for taken_from in [3, 9] {
            let mut window = bag_with(&[(3, 1), (9, 2)], 0);
            let had = lend(&mut window).unwrap();
            add_to(&mut window, taken_from, -1);

            assert!(!take_back(&mut window, had));
            assert_eq!(window.store().total_count(RIBBON), 3);
            assert!(ribbons_at(&window, 3).is_some_and(|count| count > 0));
        }
    }

    /// Whatever else happened to the bag, only what was lent is taken.
    #[test]
    fn no_more_than_the_one_is_ever_taken_back() {
        let mut window = bag_with(&[(3, 2)], 0);
        let had = lend(&mut window).unwrap();
        add_to(&mut window, 3, 4);

        assert!(take_back(&mut window, had));
        assert_eq!(ribbons_at(&window, 3), Some(6));

        // And with every pile down to its last one, none is.
        let mut window = bag_with(&[(3, 1), (9, 1)], 0);
        assert!(!take_back(&mut window, 1));
        assert_eq!(window.store().total_count(RIBBON), 2);
    }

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
