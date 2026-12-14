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
//! `set_room_phase` only records a request. The manager keeps a small stack
//! of phases at `+0xB8`: `+0x14` is the current one, `+0x18` the one asked
//! for (`-1` when there is none), `+0x1C` onwards the phases to return to and
//! `+0x3C` how many of those there are. The save screen is phase 6, and when
//! it closes the manager goes back to whatever was current before.
//!
//! So saving anywhere is those two writes, made when the player asks.
//!
//! # When it is allowed
//!
//! When the game itself would put a message on screen. The routine that does
//! that, `0x0054F620`, is the nearest thing the game has to "is the player
//! free to be asked something", and a typewriter's question is exactly such a
//! message. It requires the current phase to be 1 (`cmp eax, 1` at
//! `0x0054F7C0`) and then five more things, each skipped when its object does
//! not exist (`0x0054F7C9` to `0x0054F89F`):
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
//! have room, because `set_room_phase` writes to it without looking.
//!
//! What each of the five objects is has not been worked out, and it is not
//! established that every scripted sequence trips one of them. What is
//! established is that the game trusts these tests before interrupting the
//! player with a prompt.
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
//! writes are made on the game's own thread, at the top of the routine that
//! runs the room manager's phases for the frame (`0x0060A230`); writing the
//! phase stack from any other thread would race the game's use of it.
//!
//! That routine is the room manager's: its per-frame routine (`0x00610BB0`)
//! ends in a jump to it whenever the game is not paused. It first applies the
//! phase asked for, if any (`cmp [esi+0x18], -1` at `0x0060A236`), and then
//! calls the current one. Asking for the save screen just before that is the
//! state the typewriter leaves for the next frame, one frame sooner.
//!
//! The first version did this from inside a bag accessor instead. Those run
//! every frame only while a partner is in the party; with Rebecca alone at the
//! start of the game nothing asks for a bag while she walks, and the key did
//! nothing until Billy joined. The accessors still carry the request when the
//! frame hook could not be installed.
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

/// The phase in which the game is simply being played.
const PHASE_PLAYING: i32 = 1;
/// The save screen.
const PHASE_SAVING: usize = 6;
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

/// The byte the save list labels an entry with.
const LABEL: usize = 0x28;
/// What the game writes there for the save offered when it is finished.
const LABEL_GAME_FINISHED: u8 = 0x0C;
/// The label of the area a new game starts in, for when nothing better is
/// known: a save made on the train carries it.
const LABEL_FIRST_AREA: u8 = 1;

/// Where the room manager keeps the room being played: a pointer at `+0x20`
/// to the room's record, whose number is at `+0xC` (`mov eax, [edi+0x20];
/// push dword ptr [eax+0xC]` at `0x0060D4F4`, and the same at `0x0060DC25`).
const ROOM_RECORD: usize = 0x20;
const ROOM_NUMBER: usize = 0xC;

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

static ROOM_MANAGER: AtomicUsize = AtomicUsize::new(0);
static LABEL_HOLDER: AtomicUsize = AtomicUsize::new(0);
static SET_ROOM_PHASE: AtomicUsize = AtomicUsize::new(0);
static PROMPT_GUARDS: [AtomicUsize; 5] = [
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
];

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

/// Set once the per-frame hook is in; from then on the accessors leave the
/// request to it.
static ON_FRAME: AtomicBool = AtomicBool::new(false);
/// Where the trampoline over the phase routine rejoins it.
static PHASES_RUN_CONTINUE: AtomicUsize = AtomicUsize::new(0);

/// `push esi; mov esi, ecx; mov eax, [esi+0x18]`: three instructions, six
/// bytes, none relative to where it sits. The jump takes five, so all three
/// move to the trampoline.
const PHASES_RUN_PROLOGUE: [u8; 6] = [0x56, 0x8B, 0xF1, 0x8B, 0x46, 0x18];

/// Switches the feature on. `key` is the virtual-key code that asks for it.
///
/// # Safety
/// The addresses must belong to the build actually running, and its code
/// section must be decrypted.
pub unsafe fn enable(addresses: &Addresses, key: i32) {
    ROOM_MANAGER.store(addresses.room_manager, Ordering::Relaxed);
    LABEL_HOLDER.store(addresses.save_label_holder, Ordering::Relaxed);
    SET_ROOM_PHASE.store(addresses.set_room_phase, Ordering::Relaxed);
    for (slot, address) in PROMPT_GUARDS.iter().zip(addresses.prompt_guards) {
        slot.store(address, Ordering::Relaxed);
    }
    KEY.store(key, Ordering::Relaxed);
    ENABLED.store(true, Ordering::Relaxed);

    // Safety: passed on from the caller.
    unsafe { hook_the_frame(addresses) };

    log_info!(
        "Save anywhere: {} on the keyboard, or both sticks clicked together.",
        key_name(key)
    );
}

/// Puts a jump to `frame_stub` over the start of the phase routine.
///
/// # Safety
/// As for `enable`.
unsafe fn hook_the_frame(addresses: &Addresses) {
    PHASES_RUN_CONTINUE.store(addresses.room_phases_run_continue, Ordering::Relaxed);

    let Some(jump) = crate::hook::detour::jump_bytes(
        addresses.room_phases_run,
        frame_stub as unsafe extern "C" fn() as usize,
    ) else {
        log_warn!("Save anywhere: the frame hook is out of jump range; the key works only with a partner.");
        return;
    };

    // The six bytes are not written in one step, and the routine runs every
    // frame of play. It is not running yet: this is done a few milliseconds
    // after the code is decrypted, long before there is a room to play in,
    // and the room manager's frame (`0x00610BB0`) is what reaches it.
    //
    // Pad the sixth byte, which the jump leaves behind half an instruction.
    let mut bytes = [0x90u8; PHASES_RUN_PROLOGUE.len()];
    bytes[..jump.len()].copy_from_slice(&jump);

    // Safety: `write_expecting` refuses unless the six bytes are the ones
    // read in the dump, which also says the code is decrypted.
    match unsafe { crate::hook::patch::Patch::write_expecting(addresses.room_phases_run, &PHASES_RUN_PROLOGUE, &bytes) } {
        Some(patch) => {
            // Leaked, like the typewriter watcher: nothing removes it, and
            // the bytes it replaced live inside it.
            std::mem::forget(patch);
            ON_FRAME.store(true, Ordering::Release);
            log_info!("Save anywhere: hooked into the room's frame.");
        }
        None => log_warn!("Save anywhere: could not hook the room's frame; the key works only with a partner."),
    }
}

/// Trampoline over the start of the routine that runs the room's phases.
///
/// # Safety
/// Reached only through the jump written over the first three instructions
/// of that routine, with `ecx` holding the phase stack. Those instructions are
/// re-executed here after the handler, so the pending phase is read after it
/// may have changed.
#[unsafe(naked)]
unsafe extern "C" fn frame_stub() {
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
        continue_at = sym PHASES_RUN_CONTINUE,
    )
}

extern "C" fn on_frame(phases: usize) {
    if !WANTED.load(Ordering::Acquire) {
        return;
    }

    // Only the room manager's own stack. The routine has one caller today,
    // but the check costs nothing next to opening a screen on the wrong one.
    // Wrapping: the pointer is the game's, and a plain add could panic here,
    // outside `run`'s guard, in a debug build.
    let is_the_rooms = pointer_at(ROOM_MANAGER.load(Ordering::Relaxed)).is_some_and(|manager| manager.wrapping_add(PHASES) == phases);
    if is_the_rooms {
        run();
    }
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

    let Some(room) = current_room() else { return };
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

/// The number of the room being played, as the room manager has it.
fn current_room() -> Option<i32> {
    let manager = pointer_at(ROOM_MANAGER.load(Ordering::Relaxed))?;
    let record = pointer_at(manager + ROOM_RECORD)?;
    memory::read_i32(record + ROOM_NUMBER)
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
    let holder = pointer_at(LABEL_HOLDER.load(Ordering::Relaxed))?;
    byte_at(holder + LABEL)
}

/// Opens the save screen if it was asked for and the game allows it. Called
/// from the bag accessors, and does nothing once the frame hook is in.
///
/// # Safety
/// Must be called on the game's own thread, with the addresses given to
/// `enable` belonging to the build that is running.
pub unsafe fn run_if_requested() {
    // The whole cost on every other frame of the session.
    if !WANTED.load(Ordering::Acquire) || ON_FRAME.load(Ordering::Acquire) {
        return;
    }

    run();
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

        let manager = match look() {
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

/// Reads what the game's own tests read, and answers with the room manager
/// when every one of them would let a prompt through.
fn look() -> Result<usize, String> {
    let manager = pointer_at(ROOM_MANAGER.load(Ordering::Relaxed))
        .ok_or_else(|| "the game has no room manager yet".to_string())?;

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

/// Why the phase stack rules a save out, if it does.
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
/// read, which is treated as busy by the caller: better not to save than to
/// save on a guess.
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
        guards.flag_a = Some(byte_at(inner + 0x280)?);
    }

    if let Some(object) = pointer_at(global(3)) {
        guards.flag_b = Some(byte_at(object + 0x678)?);
    }

    if let Some(object) = pointer_at(global(4)) {
        let inner = pointer_at(object + 0x20)?;
        guards.flags_c = Some(memory::read_i32(inner + 0xC)?);
    }

    Some(guards)
}

/// Puts the label of the player's last known area where the save reads it.
fn write_label() {
    let Some(holder) = pointer_at(LABEL_HOLDER.load(Ordering::Relaxed)) else {
        log_warn!("Save anywhere: no label holder; the entry keeps whatever label the game has.");
        return;
    };

    let Some(live) = byte_at(holder + LABEL) else {
        return;
    };

    // The room the player is standing in settles it when it is a save room;
    // otherwise the last one they were in.
    let room = current_room();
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

/// The pointer stored at `address`, if it can be read and is not null.
fn pointer_at(address: usize) -> Option<usize> {
    if address == 0 {
        return None;
    }
    memory::read_i32(address)
        .map(|value| value as u32 as usize)
        .filter(|pointer| *pointer != 0)
}

fn byte_at(address: usize) -> Option<u8> {
    memory::read_array::<1>(address).map(|bytes| bytes[0])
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
    fn the_screen_opens_only_while_the_game_is_being_played() {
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
