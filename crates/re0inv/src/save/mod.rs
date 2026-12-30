//! Making the extra slots survive a save and a reload.
//!
//! # The bug this exists for
//!
//! The game's save holds a sixty-four byte bag per character, six slots wide.
//! That is all this mod ever puts in front of it, so that is all that reaches
//! the file. Save with something in slot nine, reload, and it is gone — with no
//! warning, because as far as the game is concerned nothing was ever there.
//!
//! The item box has the same problem in a starker form: it exists only in this
//! mod's memory, so quitting loses it entirely.
//!
//! # Where the data goes
//!
//! Beside the save, never inside it. See `file` for why that trade is not close.
//!
//! # When
//!
//! Two mid-function sites, each holding the save slot in a register:
//!
//! ```asm
//! 0x006136D9  imul edi, 0x1C850   ; saving:  edi is the slot
//! 0x006127E1  imul esi, 0x1C850   ; loading: esi is the slot
//! ```
//!
//! `0x1C850` is the size of one slot, and twenty of them plus a header is
//! exactly the 2337008 bytes a vanilla save occupies — which is what says these
//! two are the right instructions.
//!
//! Saving is answered on the spot: the stores hold what the player has, and the
//! file can be written there and then.
//!
//! Loading cannot be, quite. The game copies the slot into its own state right
//! *after* this point, in the same routine: flags, objects in the world, and
//! the two bags (`0x004DDCE0`, called at `0x00612861`). So the load only
//! stages what it read, and `store::registry` applies it when the bag is first
//! asked for. What can be decided on the spot is whether the record belongs
//! to the save at all, because the slot about to be copied is already in
//! memory: see `reconcile`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::logging::{log_debug, log_info, log_warn};
use crate::game::addresses::Addresses;
use crate::game::inventory::{Item, BAG_SIZE};
use crate::hook::patch::Patch;
use crate::store::registry::{self, Restore};

pub mod backup;
pub mod file;
mod reconcile;

use file::{SaveFile, SlotData, StoreData};
use reconcile::Fit;

/// Highest save slot the game has.
const SAVE_SLOTS: u32 = 20;

/// `imul edi, 0x1C850` — the save path's slot arithmetic.
const SAVE_SLOT_SIZE: [u8; 6] = [0x69, 0xFF, 0x50, 0xC8, 0x01, 0x00];
/// `imul esi, 0x1C850` — the load path's.
const LOAD_SLOT_SIZE: [u8; 6] = [0x69, 0xF6, 0x50, 0xC8, 0x01, 0x00];

/// The game's save manager, noted by the two trampolines as they run. Its
/// file image of the twenty slots starts at `+0x23A7C8` (`lea eax,
/// [edi+0x23A7C8]` at `0x006127E7`).
static SAVE_MANAGER: AtomicUsize = AtomicUsize::new(0);

/// Where the manager keeps the slots as they are in the file.
const FILE_IMAGE: usize = 0x23_A7C8;
/// One slot's size, the stride both hooked `imul`s use.
const SLOT_BYTES: usize = 0x1_C850;
/// The byte in a slot that labels it in the save list.
const SLOT_LABEL: usize = 4;
/// The two bags in a slot, each six items, the personal item and the equipped
/// index, copied from here into the bag at that offset of the game's object
/// (`lea eax, [edi+0x1C854]` at `0x00612858`, over a slot at `+0xC8`; the
/// second is `0x3C` bytes further on, `0x004DDCF1`).
const SLOT_BAGS: [(u32, usize); 2] = [(0x20, 0x1_C78C), (0x60, 0x1_C7C8)];

static SAVE_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static LOAD_CONTINUE: AtomicUsize = AtomicUsize::new(0);
static NEW_GAME: AtomicUsize = AtomicUsize::new(0);

/// Where the side file lives, decided once at startup.
static PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What the box of the game being played holds, while there is no box to hold
/// it: the feature is switched off, or not in this build. `None` until a load
/// or a new game says.
static BOX_SET_ASIDE: Mutex<Option<Vec<Item>>> = Mutex::new(None);

// --- Telling the player's save from the game's own housekeeping ---
//
// The two hooked routines are per-slot copies, and the game has bulk uses for
// both: reading its save file imports slot 0, then 1, and so on to 19, and
// creating a fresh file writes all twenty the same way. Twenty calls,
// milliseconds apart, that are not the player loading or saving anything.
// Seen in a live log as twenty "Loading slot" lines at startup.
//
// A load in that run is harmless — nothing is registered yet — but forty log
// lines bury the one load that matters. A save in that run is not harmless:
// each call would stamp the live inventory into that slot's record. So a call
// that continues a run is recognised by its shape, consecutive slot and short
// gap, and treated as housekeeping: logged quietly, and for saving, skipped.

/// A call for the slot after the last one, this soon after it, is the same run.
const RUN_GAP: Duration = Duration::from_secs(2);

struct Run {
    last_slot: u32,
    at: Instant,
    length: u32,
}

static LOAD_RUN: Mutex<Option<Run>> = Mutex::new(None);
static SAVE_RUN: Mutex<Option<Run>> = Mutex::new(None);

/// Records this call and says whether it continues a consecutive run, and how
/// long that run is now.
fn note_call(run: &Mutex<Option<Run>>, slot: u32) -> (bool, u32) {
    let Ok(mut run) = run.lock() else {
        return (false, 1);
    };

    let now = Instant::now();
    let length = match run.as_ref() {
        Some(previous)
            if slot == previous.last_slot + 1 && now.duration_since(previous.at) < RUN_GAP =>
        {
            previous.length + 1
        }
        _ => 1,
    };

    *run = Some(Run {
        last_slot: slot,
        at: now,
        length,
    });

    (length > 1, length)
}

pub struct Persistence {
    patches: Vec<Patch>,
}

/// The installed hooks, kept because the bytes they replaced live inside.
static INSTALLED: Mutex<Option<Persistence>> = Mutex::new(None);

/// Puts back the bytes the save hooks replaced.
///
/// # Safety
/// The game module must still be mapped.
pub unsafe fn remove_installed() {
    let Ok(mut installed) = INSTALLED.lock() else {
        log_warn!("Persistence registry is poisoned; refusing to touch the game's code.");
        return;
    };

    if let Some(mut persistence) = installed.take() {
        persistence.remove();
        log_info!("Persistence hooks removed.");
    }
}

impl Persistence {
    /// Installs the hooks and registers them for removal in one step, so an
    /// installed-but-unregistered state cannot exist.
    ///
    /// `code` is the game's code section; a patch target outside it belongs to
    /// someone else.
    ///
    /// # Safety
    /// The addresses must belong to the build actually running, and the code
    /// section must be decrypted.
    pub unsafe fn install(addresses: &Addresses, path: PathBuf, code: std::ops::Range<usize>) {
        if let Ok(mut slot) = PATH.lock() {
            *slot = Some(path.clone());
        }

        let mut patches = Vec::new();

        SAVE_CONTINUE.store(addresses.save_slot + SAVE_SLOT_SIZE.len(), Ordering::Relaxed);
        LOAD_CONTINUE.store(addresses.load_slot + LOAD_SLOT_SIZE.len(), Ordering::Relaxed);

        crate::hook::detour::jump_over(
            &mut patches,
            "saving a slot",
            addresses.save_slot,
            &SAVE_SLOT_SIZE,
            save_stub as unsafe extern "C" fn() as usize,
        );

        crate::hook::detour::jump_over(
            &mut patches,
            "loading a slot",
            addresses.load_slot,
            &LOAD_SLOT_SIZE,
            load_stub as unsafe extern "C" fn() as usize,
        );

        install_new_game(addresses, &mut patches, code);

        log_info!("Persistence: {} patch(es) applied, file {}.", patches.len(), path.display());
        describe_file(&path);

        if let Ok(mut installed) = INSTALLED.lock() {
            *installed = Some(Persistence { patches });
        }
    }

    /// # Safety
    /// The game module must still be mapped.
    pub unsafe fn remove(&mut self) {
        for patch in self.patches.iter().rev() {
            patch.revert();
        }
        self.patches.clear();
    }
}

unsafe fn install_new_game(addresses: &Addresses, patches: &mut Vec<Patch>, code: std::ops::Range<usize>) {
    let Some(target) = crate::hook::detour::call_target(addresses.new_game) else {
        log_warn!("New game does not start with a call where expected.");
        return;
    };

    // Reading the target back means any call instruction passes the byte
    // check, including one another mod already redirected out of the module.
    // Chaining into a stranger's stub works right up until they unload, and
    // then a new game jumps into freed memory. Outside the code section means
    // it is not the game's own function, and this site is skipped.
    if !code.contains(&target) {
        log_warn!(
            "New game already redirected outside the game's code (0x{target:08X}); \
             leaving that site alone."
        );
        return;
    }

    NEW_GAME.store(target, Ordering::Relaxed);

    let expected = crate::hook::detour::call_bytes(addresses.new_game, target);
    let bytes = crate::hook::detour::call_bytes(
        addresses.new_game,
        new_game_stub as unsafe extern "C" fn() as usize,
    );

    match Patch::write_expecting(addresses.new_game, &expected, &bytes) {
        Some(patch) => patches.push(patch),
        None => log_warn!("Could not hook the start of a new game."),
    }
}

// --- The trampolines ---

/// The save and load stubs differ only in which register holds the slot and
/// which handler hears about it.
macro_rules! slot_stub {
    ($name:ident, $register:tt, $this:tt, $handler:ident, $continue_at:ident) => {
        /// Runs where the game works out where a save slot lives.
        ///
        /// # Safety
        /// Reached only through the jump written over the `imul`, so the named
        /// register holds the slot index. The `imul` is re-executed at the end,
        /// which also recreates the flag state the original left behind.
        #[unsafe(naked)]
        unsafe extern "C" fn $name() {
            core::arch::naked_asm!(
                // The manager these routines belong to is still in a register
                // at both sites; noted for reading a slot's label later.
                concat!("mov dword ptr [{manager}], ", stringify!($this)),
                "pushad",
                // Aligned like the other watchers: the handler does real work —
                // file access, allocation — and compiled Rust may use SSE on
                // any of it.
                "mov ebp, esp",
                "and esp, -16",
                "sub esp, 16",
                concat!("mov [esp], ", stringify!($register)),
                "call {handler}",
                "mov esp, ebp",
                "popad",
                concat!("imul ", stringify!($register), ", 0x1C850"),
                "jmp dword ptr [{continue_at}]",
                handler = sym $handler,
                continue_at = sym $continue_at,
                manager = sym SAVE_MANAGER,
            )
        }
    };
}

// Saving: `this` is still in `ecx` at 0x006136D9 (the next instruction is
// `add edi, ecx`). Loading: 0x006127D6 has moved it to `edi`.
slot_stub!(save_stub, edi, ecx, on_save, SAVE_CONTINUE);
slot_stub!(load_stub, esi, edi, on_load, LOAD_CONTINUE);

/// Runs when a new game begins.
///
/// # Safety
/// Reached only through the call written over the first call of that routine.
#[unsafe(naked)]
unsafe extern "C" fn new_game_stub() {
    core::arch::naked_asm!(
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "call {starting}",
        "mov esp, ebp",
        "popad",
        "jmp dword ptr [{original}]",
        starting = sym on_new_game,
        original = sym NEW_GAME,
    )
}

/// Says once, at startup, what the side file looks like and whether the game
/// folder can be written to at all. The one question every "my items vanished"
/// report needs answered first.
fn describe_file(path: &std::path::Path) {
    let probe = path.with_extension("probe");
    match std::fs::write(&probe, b"re0inv") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
        }
        Err(e) => {
            log_warn!(
                "Cannot write beside the game ({e}). Nothing put in the extra slots or the \
                 box will survive a reload until the folder is writable: {}",
                path.display()
            );
            return;
        }
    }

    match std::fs::metadata(path) {
        Ok(meta) => {
            let file = read_file();
            let slots: Vec<String> = file.slots.iter().map(|s| s.slot.to_string()).collect();
            log_info!(
                "Side file present, {} bytes, records for slot(s) [{}].",
                meta.len(),
                slots.join(", ")
            );
        }
        Err(_) => log_info!("No side file yet; the first save creates it."),
    }
}

extern "C" fn on_save(slot: u32) {
    let _ = std::panic::catch_unwind(|| {
        if slot >= SAVE_SLOTS {
            log_warn!("Save slot {slot} is outside the twenty the game has; not recording.");
            return;
        }

        // Twenty consecutive saves are the game writing a fresh file, not the
        // player. Recording those would stamp the live inventory into every
        // slot's record.
        let (housekeeping, length) = note_call(&SAVE_RUN, slot);
        if housekeeping {
            if length == SAVE_SLOTS {
                log_info!(
                    "The game wrote all twenty slots in one go (a new save file); \
                     the mod's records were left alone."
                );
            } else {
                log_debug!("Save of slot {slot} continues a run of {length}; not recording.");
            }
            return;
        }

        // Whatever is about to be written as this save's label is where the
        // player is, as far as the game knows.
        if let Some(label) = crate::feature::save_anywhere::live_label() {
            crate::feature::save_anywhere::remember_label(label);
        }

        let stores: Vec<StoreData> = registry::snapshot()
            .into_iter()
            .map(|(offset, position, items)| StoreData {
                offset: offset as u32,
                position: position as u16,
                items,
            })
            .collect();

        let mut current = read_file();

        // What the live session does not own is carried forward, never
        // replaced. With the box switched off there is no box to ask, and
        // recording the resulting nothing would erase what a previous session
        // stored — turning a feature off must not cost the player its
        // contents. The same goes for the stores if none are registered.
        //
        // The box carried is the one of the game being played, which is not
        // always the one last saved in this slot.
        let previous = current.get(slot as u8);

        let box_items = if crate::feature::item_box::exists() {
            crate::feature::item_box::contents()
        } else {
            box_set_aside()
                .or_else(|| previous.map(|p| p.box_items.clone()))
                .unwrap_or_default()
        };

        let stores = if stores.is_empty() {
            previous.map(|p| p.stores.clone()).unwrap_or_default()
        } else {
            stores
        };

        let data = SlotData {
            slot: slot as u8,
            box_items,
            stores,
        };

        // Occupied slots, not record length: the records keep every slot so
        // positions survive, and logging the padding as items reads as loot
        // appearing out of nowhere.
        let carried: usize = data.stores.iter().map(|s| occupied(&s.items)).sum();
        log_info!(
            "Saving slot {slot}: {} in the box, {carried} across {} bag(s).",
            occupied(&data.box_items),
            data.stores.len()
        );

        for store in &data.stores {
            log_info!(
                "  bag +0x{:02X}: the saved six at slot {}, items [{}].",
                store.offset,
                store.position + 1,
                ids(&store.items)
            );
        }

        current.put(data);
        write_file(&current);

        // The game writes its own file after this returns; the copy waits
        // for that, so the two it keeps belong together.
        backup::request(backup::Reason::Save(slot));
    });
}

/// Item ids as the log shows them, empties as dots.
fn ids(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| {
            if item.is_empty() {
                ".".to_string()
            } else {
                item.id.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

extern "C" fn on_load(slot: u32) {
    let _ = std::panic::catch_unwind(|| {
        registry::discard_staged();

        // The menu object of the session being replaced is freed with it. A
        // redraw against its old address is what closed the game on every
        // load after a death.
        crate::hook::panel::forget_menu();

        // Everything registered so far belongs to the session being replaced.
        // The owners are heap addresses that may be dead after the load, and a
        // stale entry would be written into the next save as a duplicate. The
        // live bags re-register on their next accessor call, and pick up the
        // staged restore below as they do.
        registry::forget_all();

        // Whatever the box held belongs to the session being replaced too. If
        // this save has box contents recorded, they are put in below; if not,
        // empty is the honest answer.
        crate::feature::item_box::set_contents(Vec::new());
        set_box_aside(Vec::new());
        crate::feature::recovery::forget();

        if slot >= SAVE_SLOTS {
            return;
        }

        // The game importing its save file calls this for every slot in turn.
        // Nothing is registered at that point, so the wipe above costs
        // nothing; what has to be told apart is the log, and the staging.
        let (housekeeping, length) = note_call(&LOAD_RUN, slot);

        let mut file = read_file();

        if housekeeping {
            if length == SAVE_SLOTS {
                let recorded: Vec<String> =
                    file.slots.iter().map(|s| s.slot.to_string()).collect();
                log_info!(
                    "The game read all twenty slots in one go (its save file); \
                     the mod has records for slot(s) [{}].",
                    recorded.join(", ")
                );
            } else {
                log_debug!("Load of slot {slot} continues a run of {length}.");
            }
        }

        // Nothing is staged for a slot the game is only passing over. The
        // record of the last slot in the sweep used to stay staged when it
        // was done, harmless while everything staged died a minute later.
        // A record nobody has asked about now waits for as long as it takes,
        // and one left behind by the sweep would wait through a new game and
        // be written into its saves. The first slot of a sweep cannot be
        // told from a real load when it arrives; the second call clears what
        // it staged, at the top of this function.
        if housekeeping {
            return;
        }

        // Forgotten first: a slot whose label is not an area's would
        // otherwise leave the previous session's in place.
        crate::feature::save_anywhere::forget();
        remember_label_of(slot);

        let Some(data) = file.take(slot as u8) else {
            log_info!("Slot {slot} has nothing recorded beside it; loading as the game saved it.");
            return;
        };

        log_info!(
            "Loading slot {slot}: {} in the box, {} bag(s) to widen.",
            occupied(&data.box_items),
            data.stores.len()
        );

        for store in &data.stores {
            log_info!(
                "  bag +0x{:02X}: the saved six recorded at slot {}, items [{}].",
                store.offset,
                store.position + 1,
                ids(&store.items)
            );
        }

        registry::stage(fit_to_the_save(data.stores, |offset| saved_six(slot, offset)));

        // The box has no counterpart in the save to be checked against. It
        // used to wait for a bag to match and was thrown away when none did,
        // which cost players everything they had stored. It is this slot's
        // box; at worst it is an older one, and that is the cheaper mistake.
        if !data.box_items.is_empty() {
            if !crate::feature::item_box::exists() {
                log_info!(
                    "There is no item box in this session. What this save has in it, {} item(s), \
                     stays in the file beside it.",
                    occupied(&data.box_items)
                );
                set_box_aside(data.box_items);
                return;
            }
            crate::feature::item_box::set_contents(data.box_items);
        }
    });
}

/// The box of the game being played, when there is no box to ask.
pub fn box_set_aside() -> Option<Vec<Item>> {
    BOX_SET_ASIDE.lock().ok()?.clone()
}

pub(crate) fn set_box_aside(items: Vec<Item>) {
    if let Ok(mut aside) = BOX_SET_ASIDE.lock() {
        *aside = Some(items);
    }
}

/// Every lock taken in here while the game waits, as the hang watchdog
/// reports it.
pub fn lock_states() -> Vec<(&'static str, &'static str)> {
    vec![("box set aside", crate::debug::hang::describe_lock(&BOX_SET_ASIDE))]
}

/// The six slots of one bag in the save about to be loaded, straight from the
/// manager's image of the file.
fn saved_six(slot: u32, offset: u32) -> Option<[Item; BAG_SIZE]> {
    let manager = SAVE_MANAGER.load(Ordering::Relaxed);
    let (_, bag) = SLOT_BAGS.iter().find(|(at, _)| *at == offset)?;
    if manager == 0 {
        return None;
    }

    let at = manager + FILE_IMAGE + slot as usize * SLOT_BYTES + bag;
    let bytes = crate::debug::memory::read_array::<{ BAG_SIZE * 8 }>(at)?;
    let field = |index: usize| i32::from_le_bytes([bytes[index], bytes[index + 1], bytes[index + 2], bytes[index + 3]]);

    Some(std::array::from_fn(|item| Item {
        id: field(item * 8),
        count: field(item * 8 + 4),
    }))
}

/// Turns a slot's records into what the registry should put back, given the
/// six the save itself holds for each bag.
///
/// A file can hold two records for one bag; the one that fits the save is
/// used, and the other is dropped. Without the save to compare with, every
/// record is staged as it is and the registry compares them with the bags
/// once the game has filled them in.
fn fit_to_the_save(stores: Vec<StoreData>, saved: impl Fn(u32) -> Option<[Item; BAG_SIZE]>) -> Vec<Restore> {
    let mut restores: Vec<Restore> = Vec::new();
    // Bags already settled by a record that fits exactly.
    let mut settled: Vec<usize> = Vec::new();

    for store in stores {
        let offset = store.offset as usize;
        let position = store.position as usize;

        let Some(six) = saved(store.offset) else {
            restores.push(Restore { offset, position, items: store.items });
            continue;
        };

        if settled.contains(&offset) {
            continue;
        }

        match reconcile::fit(&store.items, position, &six) {
            Fit::Exact(position) => {
                restores.retain(|restore| restore.offset != offset);
                restores.push(Restore { offset, position, items: store.items });
                settled.push(offset);
            }
            Fit::Mended { items, position } => {
                log_warn!(
                    "Bag +0x{offset:02X}: the save has [{}] and the record beside it [{}]. \
                     Put together, keeping what either holds: [{}].",
                    ids(&six),
                    ids(&store.items),
                    ids(&items)
                );
                if restores.iter().all(|restore| restore.offset != offset) {
                    restores.push(Restore { offset, position, items });
                }
            }
            Fit::Foreign => log_warn!(
                "Bag +0x{offset:02X}: the save has [{}] and the record beside it [{}]. \
                 That record is of another save; it is left alone.",
                ids(&six),
                ids(&store.items)
            ),
        }
    }

    restores
}

/// Notes the label of the slot being loaded, read from the manager's image
/// of the file. Loading does not restore it to where the game keeps it live.
fn remember_label_of(slot: u32) {
    let manager = SAVE_MANAGER.load(Ordering::Relaxed);
    if manager == 0 {
        return;
    }

    let at = manager + FILE_IMAGE + slot as usize * SLOT_BYTES + SLOT_LABEL;
    if let Some([label]) = crate::debug::memory::read_array::<1>(at) {
        crate::feature::save_anywhere::remember_label(label);
    }
}

extern "C" fn on_new_game() {
    let _ = std::panic::catch_unwind(|| {
        crate::feature::save_anywhere::forget();
        registry::discard_staged();
        crate::hook::panel::forget_menu();
        registry::forget_all();
        crate::feature::item_box::set_contents(Vec::new());
        set_box_aside(Vec::new());
        crate::feature::recovery::forget();
        log_info!("New game: the box and the extra slots start empty.");
    });
}

// --- The file ---

fn read_file() -> SaveFile {
    let Some(path) = path() else {
        return SaveFile::default();
    };

    let Ok(bytes) = std::fs::read(&path) else {
        // Not there yet is the normal case, not a fault.
        return SaveFile::default();
    };

    match SaveFile::decode(&bytes) {
        Ok(file) => file,
        Err(e) => {
            // Starting over from empty is unavoidable, but quietly rewriting
            // the file on the next save would erase every slot's record over
            // one bad byte. Moved aside instead, so the bytes survive for a
            // rescue by hand.
            let quarantine = path.with_extension("bad");
            log_warn!("Cannot read {}: {e}.", path.display());

            match std::fs::rename(&path, &quarantine) {
                Ok(()) => log_warn!("Moved aside as {}.", quarantine.display()),
                Err(e) => log_warn!("Could not move it aside: {e}."),
            }

            SaveFile::default()
        }
    }
}

/// Writes the side file, through a temporary so a crash mid-write cannot leave
/// a half-written one behind.
fn write_file(file: &SaveFile) {
    let Some(path) = path() else { return };

    let temporary = path.with_extension("tmp");

    if let Err(e) = std::fs::write(&temporary, file.encode()) {
        log_warn!("Could not write {}: {e}.", temporary.display());
        return;
    }

    if let Err(e) = std::fs::rename(&temporary, &path) {
        log_warn!("Could not replace {}: {e}.", path.display());
    }
}

fn path() -> Option<PathBuf> {
    PATH.lock().ok()?.clone()
}


/// Items actually present in a record, ignoring the empty padding.
fn occupied(items: &[Item]) -> usize {
    items.iter().filter(|item| !item.is_empty()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_slots_form_a_run_and_anything_else_starts_over() {
        let run = Mutex::new(None);

        assert_eq!(note_call(&run, 0), (false, 1));
        assert_eq!(note_call(&run, 1), (true, 2));
        assert_eq!(note_call(&run, 2), (true, 3));

        // The player picking slot 7 after the sweep reached 2.
        assert_eq!(note_call(&run, 7), (false, 1));
        // Saving the same slot twice is two saves, not a run.
        assert_eq!(note_call(&run, 7), (false, 1));
        // Going backwards is not a run either.
        assert_eq!(note_call(&run, 6), (false, 1));
    }

    #[test]
    fn a_full_sweep_is_recognised_at_its_last_slot() {
        let run = Mutex::new(None);
        let mut last = (false, 0);
        for slot in 0..SAVE_SLOTS {
            last = note_call(&run, slot);
        }
        assert_eq!(last, (true, SAVE_SLOTS));
    }

    #[test]
    fn a_stale_run_does_not_continue() {
        let run = Mutex::new(Some(Run {
            last_slot: 4,
            at: Instant::now() - RUN_GAP - Duration::from_millis(1),
            length: 5,
        }));

        assert_eq!(note_call(&run, 5), (false, 1));
    }

    // --- A save and a load, from end to end ---
    //
    // The two handlers as the game calls them, with a block of memory playing
    // the save manager and these helpers playing the copies the game makes
    // right after: its own bags into the slot, and the slot into its bags.

    use crate::game::inventory::{Bag, SLOT_TWO_FILLER};
    use crate::store::registry::tests::{fresh_owner, game_takes_one, game_writes, serial, view_of, FIRST, SECOND};

    const SLOT: u32 = 7;
    const HOOKSHOT: i32 = 104;

    struct Game {
        owner: usize,
        manager: Vec<u8>,
        folder: PathBuf,
    }

    impl Game {
        fn new(name: &str) -> Game {
            let folder = std::env::temp_dir().join(format!("re0inv-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            *PATH.lock().unwrap() = Some(folder.join("re0inv_saves.bin"));

            let manager = vec![0u8; FILE_IMAGE + SAVE_SLOTS as usize * SLOT_BYTES];
            SAVE_MANAGER.store(manager.as_ptr() as usize, Ordering::Relaxed);

            Game { owner: fresh_owner(), manager, folder }
        }

        fn bag_in_slot(offset: usize) -> usize {
            let (_, bag) = SLOT_BAGS.iter().find(|(at, _)| *at as usize == offset).unwrap();
            FILE_IMAGE + SLOT as usize * SLOT_BYTES + bag
        }

        /// The six in the save, as the file has them.
        fn put_in_slot(&mut self, offset: usize, six: &[Item; BAG_SIZE]) {
            let at = Self::bag_in_slot(offset);
            for (index, item) in six.iter().enumerate() {
                self.manager[at + index * 8..][..4].copy_from_slice(&item.id.to_le_bytes());
                self.manager[at + index * 8 + 4..][..4].copy_from_slice(&item.count.to_le_bytes());
            }
        }

        fn saves(&mut self) {
            on_save(SLOT);
            for offset in [FIRST, SECOND] {
                let own = unsafe { ((self.owner + offset) as *const Bag).read_volatile() };
                self.put_in_slot(offset, &own.items);
            }
        }

        fn loads(&mut self) {
            on_load(SLOT);
            for offset in [FIRST, SECOND] {
                let six = saved_six(SLOT, offset as u32).unwrap();
                let own = (self.owner + offset) as *mut Bag;
                unsafe {
                    let mut bag = own.read_volatile();
                    bag.items = six;
                    own.write_volatile(bag);
                }
            }
        }

        fn carries(&self, offset: usize) -> Vec<i32> {
            let view = view_of(self.owner, offset);
            registry::with_view(view, |window| window.store().as_slice().iter().map(|item| item.id).collect())
                .unwrap_or_default()
        }
    }

    impl Drop for Game {
        fn drop(&mut self) {
            SAVE_MANAGER.store(0, Ordering::Relaxed);
            *PATH.lock().unwrap() = None;
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn six(ids: [i32; BAG_SIZE]) -> [Item; BAG_SIZE] {
        ids.map(|id| if id == 0 { Item::EMPTY } else { Item { id, count: 1 } })
    }

    #[test]
    fn the_saved_six_are_read_where_the_game_copies_them_from() {
        let _turn = serial();
        let mut game = Game::new("slot");

        game.put_in_slot(FIRST, &six([1, 2, 3, 4, 5, 6]));
        game.put_in_slot(SECOND, &six([7, 0, 0, 0, 0, 8]));

        assert_eq!(saved_six(SLOT, 0x20), Some(six([1, 2, 3, 4, 5, 6])));
        assert_eq!(saved_six(SLOT, 0x60), Some(six([7, 0, 0, 0, 0, 8])));
        assert_eq!(saved_six(SLOT, 0x40), None);
    }

    /// The game goes on writing into the six it was handed after the last
    /// time it asks for them, and is told to save right then.
    #[test]
    fn everything_comes_back_from_a_save_made_after_a_late_change() {
        let _turn = serial();
        let mut game = Game::new("late");

        game_writes(game.owner, FIRST, &[3, 40, 41, 42, 43, 44]);
        game_writes(game.owner, SECOND, &[4, 50, 0, 0, 0, 0]);
        view_of(game.owner, SECOND);
        registry::with_view(view_of(game.owner, FIRST), |window| {
            window.store_mut().set(6, Item { id: HOOKSHOT, count: 1 });
            window.store_mut().set(7, Item::filler());
            window.store_mut().set(8, Item { id: 65, count: 1 });
        });

        let view = view_of(game.owner, FIRST);
        unsafe {
            let mut bag = view.read_volatile();
            bag.items = six([3, 41, 40, 42, 43, 0]);
            view.write_volatile(bag);
        }

        game.saves();
        game.loads();

        assert_eq!(game.carries(FIRST)[..9], [3, 41, 40, 42, 43, 0, HOOKSHOT, SLOT_TWO_FILLER, 65]);
        assert_eq!(game.carries(SECOND)[..2], [4, 50]);
    }

    const RIBBON: i32 = 55;

    /// A game with these ribbons, some of them on the second page.
    fn game_with_ribbons(name: &str, piles: &[(usize, i32)]) -> Game {
        let game = Game::new(name);
        game_writes(game.owner, FIRST, &[3, 40, 41, 42, 43, 44]);
        registry::with_view(view_of(game.owner, FIRST), |window| {
            window.store_mut().set(8, Item { id: 65, count: 1 });
            for &(at, count) in piles {
                window.store_mut().set(at, Item { id: RIBBON, count });
            }
        });
        game
    }

    fn all_of_it(game: &Game) -> Vec<Item> {
        registry::with_view(view_of(game.owner, FIRST), |window| window.store().as_slice().to_vec()).unwrap()
    }

    /// What the game does on its own, and what a typewriter goes on costing:
    /// one ribbon when the screen ends, and the same one again out of the save
    /// each time it is loaded.
    #[test]
    fn a_save_at_a_typewriter_costs_one_ribbon() {
        let _turn = serial();
        let mut game = game_with_ribbons("typewriter", &[(9, 3)]);

        game.saves();
        assert!(game_takes_one(game.owner, FIRST, RIBBON));
        assert_eq!(all_of_it(&game)[9], Item { id: RIBBON, count: 2 });

        for _ in 0..2 {
            game.loads();
            assert!(game_takes_one(game.owner, FIRST, RIBBON));
            assert_eq!(all_of_it(&game)[9], Item { id: RIBBON, count: 2 });
        }
    }

    /// The same two takings after a save made with the key, down to the last
    /// ribbon and with piles on both pages. Nothing in the bag may differ, in
    /// the game that goes on or in the one that is loaded.
    #[cfg(feature = "saveanywhere")]
    #[test]
    fn a_save_made_with_the_key_costs_no_ribbon() {
        use crate::feature::save_anywhere::{is_a_ribbon_lent, lend_to, settle_with};

        let _turn = serial();
        for piles in [&[(1, 3)][..], &[(1, 1)], &[(9, 2)], &[(9, 1)], &[(1, 1), (9, 1)], &[]] {
            let mut game = game_with_ribbons("key", piles);
            let before = all_of_it(&game);

            lend_to(Some(view_of(game.owner, FIRST)));
            assert_eq!(is_a_ribbon_lent(), !piles.is_empty());
            game.saves();
            assert_eq!(game_takes_one(game.owner, FIRST, RIBBON), !piles.is_empty());
            settle_with(Some(view_of(game.owner, FIRST)));

            assert!(!is_a_ribbon_lent());
            assert_eq!(all_of_it(&game), before, "going on, {piles:?}");

            // Any number of times, and the last time without this mod's file,
            // as somebody who took the mod out would.
            for with_the_file in [true, true, false] {
                if !with_the_file {
                    let _ = std::fs::remove_file(game.folder.join("re0inv_saves.bin"));
                }
                game.loads();
                game_takes_one(game.owner, FIRST, RIBBON);

                let kept = if with_the_file { 12 } else { BAG_SIZE };
                assert_eq!(all_of_it(&game)[..kept], before[..kept], "loaded, {piles:?}, file: {with_the_file}");
            }
        }
    }

    /// With `SaveNeedsRibbon=1` the key costs what a typewriter does: one when
    /// the screen ends, the same one out of the save on each load, and with
    /// none in the bag there is nothing to pay with.
    #[cfg(feature = "saveanywhere")]
    #[test]
    fn a_save_made_with_the_key_costs_one_ribbon_when_asked_to() {
        use crate::feature::save_anywhere::{ask_for_a_ribbon, can_pay, is_a_ribbon_lent, lend_to, settle_with};

        let _turn = serial();
        for (at, count) in [(1, 3), (1, 1), (9, 2), (9, 1)] {
            let mut game = game_with_ribbons("costs", &[(at, count)]);
            let left = i64::from(count) - 1;
            let ribbons = |game: &Game| all_of_it(game).iter().filter(|i| i.id == RIBBON).map(|i| i64::from(i.count)).sum::<i64>();

            assert_eq!(can_pay(Some(view_of(game.owner, FIRST))), Ok(()));
            ask_for_a_ribbon(true);
            lend_to(Some(view_of(game.owner, FIRST)));
            ask_for_a_ribbon(false);
            assert!(!is_a_ribbon_lent());

            game.saves();
            assert!(game_takes_one(game.owner, FIRST, RIBBON));
            settle_with(Some(view_of(game.owner, FIRST)));
            assert_eq!(ribbons(&game), left, "going on, {count} at {at}");
            assert_eq!(can_pay(Some(view_of(game.owner, FIRST))).is_ok(), left > 0);

            game.loads();
            assert!(game_takes_one(game.owner, FIRST, RIBBON));
            assert_eq!(ribbons(&game), left, "loaded, {count} at {at}");
        }

        assert!(can_pay(None).is_err());
    }

    /// Asking whether there is a ribbon is only asking.
    #[cfg(feature = "saveanywhere")]
    #[test]
    fn looking_for_a_ribbon_changes_nothing_in_the_bag() {
        use crate::feature::save_anywhere::can_pay;

        let _turn = serial();
        for piles in [&[(9, 1)][..], &[(1, 2)], &[]] {
            let game = game_with_ribbons("looks", piles);
            let before = all_of_it(&game);

            assert_eq!(can_pay(Some(view_of(game.owner, FIRST))).is_ok(), !piles.is_empty());
            assert_eq!(all_of_it(&game), before);
        }
    }

    /// Closed without choosing a slot, and then a typewriter: the key leaves
    /// nothing behind that would make that one free.
    #[cfg(feature = "saveanywhere")]
    #[test]
    fn a_screen_opened_with_the_key_and_closed_changes_nothing() {
        use crate::feature::save_anywhere::{lend_to, settle_with};

        let _turn = serial();
        let mut game = game_with_ribbons("closed", &[(9, 1)]);
        let before = all_of_it(&game);

        lend_to(Some(view_of(game.owner, FIRST)));
        settle_with(Some(view_of(game.owner, FIRST)));
        assert_eq!(all_of_it(&game), before);

        game.saves();
        assert!(game_takes_one(game.owner, FIRST, RIBBON));
        settle_with(Some(view_of(game.owner, FIRST)));
        assert!(!game.carries(FIRST).contains(&RIBBON));
    }

    /// Whatever was lent belongs to the game that was being played.
    #[cfg(feature = "saveanywhere")]
    #[test]
    fn a_load_forgets_what_was_lent_before_it() {
        use crate::feature::save_anywhere::{is_a_ribbon_lent, lend_to};

        let _turn = serial();
        let mut game = game_with_ribbons("forgets", &[(1, 2)]);
        game.saves();

        lend_to(Some(view_of(game.owner, FIRST)));
        game.loads();
        assert!(!is_a_ribbon_lent());

        lend_to(Some(view_of(game.owner, FIRST)));
        on_new_game();
        assert!(!is_a_ribbon_lent());
    }

    /// A save made by 1.5.0 in that same moment: the file beside it describes
    /// the six from after, the save has the ones from before. Loading it with
    /// this version has to bring back what loading it with that one lost.
    #[test]
    fn a_save_an_older_version_left_apart_from_its_record_loses_nothing() {
        let _turn = serial();
        let mut game = Game::new("apart");
        #[cfg(feature = "itembox")]
        crate::feature::item_box::enable(24);

        let mut items = six([HOOKSHOT, SLOT_TWO_FILLER, 3, 40, 0, 0]).to_vec();
        items.extend(six([41, 42, 65, 0, 0, 0]));
        let mut file = SaveFile::default();
        file.put(SlotData {
            slot: SLOT as u8,
            box_items: six([6, SLOT_TWO_FILLER, 45, 0, 0, 0]).to_vec(),
            stores: vec![StoreData { offset: 0x20, position: 0, items }],
        });
        write_file(&file);

        game.put_in_slot(FIRST, &six([3, 40, HOOKSHOT, SLOT_TWO_FILLER, 0, 0]));
        game.loads();

        let back = game.carries(FIRST);
        assert_eq!(back[..6], [3, 40, HOOKSHOT, SLOT_TWO_FILLER, 0, 0]);
        for id in [41, 42, 65] {
            assert!(back.contains(&id), "{id} did not come back: {back:?}");
        }
        assert_eq!(back.iter().filter(|&&id| id == HOOKSHOT).count(), 1);

        #[cfg(feature = "itembox")]
        assert!(crate::feature::item_box::contents().iter().any(|item| item.id == 45));
    }

    /// The slot was written over without the mod. What the record says about
    /// the bags no longer holds, and the box is still the player's box.
    #[test]
    fn a_record_of_another_save_changes_no_bag_and_keeps_the_box() {
        let _turn = serial();
        let mut game = Game::new("other");
        #[cfg(feature = "itembox")]
        crate::feature::item_box::enable(24);

        let mut items = six([1, 2, 3, 4, 40, 41]).to_vec();
        items.extend(six([42, 0, 0, 0, 0, 0]));
        let mut file = SaveFile::default();
        file.put(SlotData {
            slot: SLOT as u8,
            box_items: six([45, 0, 0, 0, 0, 0]).to_vec(),
            stores: vec![StoreData { offset: 0x20, position: 0, items }],
        });
        write_file(&file);

        game.put_in_slot(FIRST, &six([14, 15, 16, 17, 18, 19]));
        game.loads();

        let bag = game.carries(FIRST);
        assert_eq!(bag[..6], [14, 15, 16, 17, 18, 19]);
        assert!(bag[6..].iter().all(|&id| id == 0), "{bag:?}");

        #[cfg(feature = "itembox")]
        assert!(crate::feature::item_box::contents().iter().any(|item| item.id == 45));
    }

    /// The box is switched off, or this build has none. What the game being
    /// played has in it goes with that game into whichever slot it is saved,
    /// not with whatever was saved there before.
    #[test]
    fn a_box_that_is_switched_off_follows_the_game_into_another_slot() {
        const OTHER: u32 = 3;

        let _turn = serial();
        let mut game = Game::new("aside");
        crate::feature::item_box::switch_off();

        let boxed = |id: i32| six([id, 0, 0, 0, 0, 0]).to_vec();
        let mut file = SaveFile::default();
        for (slot, id) in [(SLOT, 45), (OTHER, 46)] {
            file.put(SlotData { slot: slot as u8, box_items: boxed(id), stores: Vec::new() });
        }
        write_file(&file);
        let in_the_box_of = |slot: u32| read_file().get(slot as u8).map(|data| data.box_items.clone());

        game.loads();
        on_save(OTHER);
        assert_eq!(in_the_box_of(OTHER), Some(boxed(45)));
        assert_eq!(in_the_box_of(SLOT), Some(boxed(45)));

        // A new game over an old save has a box with nothing in it.
        on_new_game();
        on_save(OTHER);
        assert_eq!(in_the_box_of(OTHER), Some(Vec::new()));
        assert_eq!(in_the_box_of(SLOT), Some(boxed(45)));
    }

    /// Two records for one bag, from versions that could write that. The one
    /// that is this save's is used wherever it stands in the file.
    #[test]
    fn of_two_records_for_a_bag_the_one_that_fits_is_used() {
        let near = StoreData { offset: 0x20, position: 0, items: six([1, 2, 3, 4, 5, 60]).to_vec() };
        let exact = StoreData { offset: 0x20, position: 0, items: six([1, 2, 3, 4, 5, 6]).to_vec() };
        let saved = |_: u32| Some(six([1, 2, 3, 4, 5, 6]));

        for order in [vec![near.clone(), exact.clone()], vec![exact.clone(), near.clone()]] {
            let restores = fit_to_the_save(order, saved);
            assert_eq!(restores.len(), 1);
            assert_eq!(restores[0].items, exact.items);
        }

        // Nothing to compare with: both wait for the bag itself.
        assert_eq!(fit_to_the_save(vec![near, exact], |_| None).len(), 2);
    }
}
