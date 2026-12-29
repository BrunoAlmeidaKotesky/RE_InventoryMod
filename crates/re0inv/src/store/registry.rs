//! Which store belongs to which of the game's bags.
//!
//! # The view the game is given
//!
//! The game reaches a bag through an accessor, every time it needs one,
//! including once per frame while drawing the inventory panel. That is the
//! point where a larger inventory becomes possible: the accessor is replaced,
//! and it answers with a sixty-four byte bag this mod owns rather than the one
//! inside the game's object.
//!
//! Writing into the game's own bag instead was tried first and does not work
//! for anything the player can see. The panel is drawn from whatever the
//! accessor returned, so changing memory the accessor did not point at changes
//! nothing on screen.
//!
//! # Keeping the two in step
//!
//! The game writes into the view it was handed, at sites this mod does not
//! intercept. So every accessor call reads the view back into the store before
//! refreshing it from the store. Whatever the game wrote at visible slot `k` is
//! still at store index `position + k`, because the window only moves while we
//! hold it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::logging::{log_debug, log_info, log_warn};
use crate::game::inventory::{Bag, Item, BAG_SIZE};
use crate::store::window::{Window, ROWS};

/// One character's storage, and the bag the game is shown in its place.
struct Entry {
    /// The object holding the game's own bag, and the offset within it. Together
    /// these identify a character's inventory across frames, which a heap
    /// address on its own does not.
    owner: usize,
    offset: usize,

    /// The bag handed to the game.
    ///
    /// A raw allocation rather than a `Box`, and never turned into a reference.
    /// The game writes into this while it is ours, and a Rust reference to
    /// memory something else is writing is undefined behaviour: the compiler is
    /// entitled to assume nothing else touches it and to keep values in
    /// registers across the writes. Every access goes through a volatile read
    /// or write of the whole structure.
    view: *mut Bag,

    /// What the game's own bag held last time this entry was looked at.
    ///
    /// Not every write goes through the accessor. Loading a save, in
    /// particular, may drop an inventory straight into the game's object. That
    /// would otherwise be invisible here, and the store would overwrite it with
    /// stale contents the next time the panel was drawn.
    mirror: Bag,

    window: Window,

    /// Last state reported to the log, so only changes are printed.
    last_reported: String,
}

impl Entry {
    /// Takes a copy of the bag the game has been writing into.
    fn read_view(&self) -> Bag {
        // Safety: the allocation is this entry's and outlives it.
        unsafe { read(self.view) }
    }

    /// Publishes a bag for the game to read.
    fn write_view(&self, bag: &Bag) {
        unsafe { write(self.view, bag) };
    }

    /// Refreshes the view from the store, after taking in whatever the game
    /// wrote into it since last time.
    fn sync(&mut self) {
        self.sync_with(|_| {});
    }

    /// `sync`, with a change to the window between taking in and publishing.
    fn sync_with(&mut self, adjust: impl FnOnce(&mut Window)) {
        let mut bag = self.read_view();
        self.window.read_from(&bag);
        adjust(&mut self.window);
        self.window.write_into(&mut bag);
        self.write_view(&bag);
    }

    /// Out in the world the game reads the equipped index off this bag and
    /// holsters what it cannot see. The screen is the only place the window
    /// may rest away from the equipped item; everywhere else it comes back.
    fn sync_for_the_world(&mut self) {
        let mut moved = false;
        self.sync_with(|window| moved = window.keep_equipped_visible());

        if moved {
            log_info!(
                "Bag +0x{:02X}: window back on the equipped item, slot {}.",
                self.offset,
                self.window.position() + 1
            );
        }
    }

    /// What every look at the bag ends with: whatever the game wrote is taken
    /// in, and the view shows the window again.
    fn settle(&mut self) {
        if crate::hook::panel::screen_holds_the_window() {
            self.sync();
        } else {
            self.sync_for_the_world();
        }
    }

    /// Makes the game's own bag say what the view says.
    ///
    /// Code that reaches it without an accessor then sees the visible slots
    /// rather than a stale copy, and it is what makes comparing the two mean
    /// anything.
    ///
    /// # Safety
    /// `own` must be this entry's bag inside the game's object, still alive.
    unsafe fn publish_to(&mut self, own: *mut Bag) {
        let published = self.read_view();
        write(own, &published);
        self.mirror = published;
    }

    /// Whether the memory this entry is keyed on still holds the bag this mod
    /// last published there, so that writing to it is writing to the game's
    /// bag and to nothing else.
    fn own_is_ours(&self) -> bool {
        let still_the_owner = crate::hook::accessor::current_owner().is_none_or(|current| current == self.owner);
        still_the_owner && read_bag_guarded(self.owner + self.offset) == Some(self.mirror)
    }

    /// Publishes a window just rebuilt from the side file.
    ///
    /// No read-back: the view still shows whatever position the old window
    /// had, and copying that into the new one is how a restore once emptied a
    /// bag. The one thing taken from the game is the equipped slot, which the
    /// file does not record and the game's bag does.
    fn publish_after_restore(&mut self, own: &Bag) {
        self.window.adopt_equipped(own.equipped_index);

        let mut bag = self.read_view();
        self.window.write_into(&mut bag);
        self.write_view(&bag);
    }

    /// Starts the store over from a bag the game filled in behind our back.
    fn reseed(&mut self, source: &Bag) {
        self.window = Window::new(self.window.store().capacity());
        self.window.read_from(source);
        self.write_view(source);
    }

    /// Reports what the game is about to be shown, when it changes.
    ///
    /// The accessor runs once per drawn frame, so this only speaks up when the
    /// answer is different from last time. Without that it would be thousands of
    /// identical lines; with it, every line is a change worth explaining.
    fn report(&mut self) {
        let bag = self.read_view();
        let ids: Vec<i32> = bag.items.iter().map(|item| item.id).collect();
        let fingerprint = format!("{}:{:?}", self.window.position(), ids);

        if self.last_reported == fingerprint {
            return;
        }
        self.last_reported = fingerprint;

        log_info!(
            "View 0x{:08X}+0x{:02X} at slot {}: {:?}  equipped {}",
            self.owner,
            self.offset,
            self.window.position() + 1,
            ids,
            bag.equipped_index
        );
    }
}

// Safety: the pointer is a plain allocation reached only through the volatile
// helpers below, and it is never freed. The reason it is a raw pointer is
// aliasing with the game, not thread ownership.
unsafe impl Send for Entry {}

// The view allocation is deliberately never freed.
//
// The game is handed its address and keeps it for as long as it likes, with no
// way for this mod to know when the last copy is gone. Freeing on drop would
// turn every stale copy into a use-after-free, and there are at most a handful
// of these for the life of the process. Leaking is the cheaper mistake.

/// Copies a bag out of memory something else may be writing.
///
/// # Safety
/// `at` must point at a readable, correctly aligned `Bag`.
unsafe fn read(at: *const Bag) -> Bag {
    at.read_volatile()
}

/// Copies a bag into memory something else may be reading.
///
/// # Safety
/// `at` must point at a writable, correctly aligned `Bag`.
unsafe fn write(at: *mut Bag, value: &Bag) {
    at.write_volatile(*value);
}

pub struct Registry {
    entries: Vec<Entry>,
    /// Slots each store gets. Read from the configuration at startup.
    capacity: usize,
}

impl Registry {
    const fn new() -> Registry {
        Registry {
            entries: Vec::new(),
            capacity: 0,
        }
    }

    fn find(&mut self, owner: usize, offset: usize) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.owner == owner && e.offset == offset)
    }
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry::new());

/// Sets how many slots each store gets. Call once, before any hook runs.
pub fn set_capacity(slots: usize) {
    if let Ok(mut registry) = REGISTRY.lock() {
        registry.capacity = slots;
        log_debug!("Store capacity set to {slots} slots.");
    }
}

/// The bag to hand the game in place of the one at `owner + offset`.
///
/// The first time a character's inventory is seen, its store is seeded from
/// what the game already has there, so an inventory that exists before the mod
/// looks at it is inherited rather than emptied.
///
/// Returns null if the store is unavailable, which the caller turns back into
/// the game's own bag. Handing over a half-initialised view would be worse than
/// not modding that call at all.
///
/// # Safety
/// `owner + offset` must point at a readable `Bag`.
pub unsafe fn view_for(owner: usize, offset: usize) -> *mut Bag {
    let Ok(mut registry) = REGISTRY.lock() else {
        return std::ptr::null_mut();
    };

    // The game's own bag, only ever touched through raw reads and writes. The
    // game writes it too, so a reference here would be a promise this code
    // cannot keep.
    let own_ptr = (owner + offset) as *mut Bag;
    let own = read(own_ptr);

    let (index, is_new) = match registry.find(owner, offset) {
        Some(index) => (index, false),
        None => {
            let capacity = registry.capacity;

            let mut window = Window::new(capacity);
            window.read_from(&own);

            log_info!(
                "New store for the bag at 0x{:08X}+0x{:02X}: {} slots.",
                owner,
                offset,
                window.store().capacity()
            );

            registry.entries.push(Entry {
                owner,
                offset,
                view: Box::into_raw(Box::new(own)),
                mirror: own,
                window,
                last_reported: String::new(),
            });

            (registry.entries.len() - 1, true)
        }
    };

    let entry = &mut registry.entries[index];

    // Someone wrote the game's own bag without going through here. Whatever it
    // put there is newer than anything the store holds, so the store restarts
    // from it rather than overwriting a freshly loaded inventory.
    let changed = entry.mirror != own;
    let mut set_aside = Vec::new();
    if changed {
        // What the store held beyond the six the game can see goes with the
        // reseed. A load puts it back from the side file a moment later; if
        // nothing does, the line further down names what was lost, because
        // that is the one thing a "my items vanished" report needs.
        set_aside = entry.window.items_out_of_view();

        log_info!(
            "Bag at 0x{:08X}+0x{:02X} changed underneath us; reseeding. \
             The game's six went from [{}] to [{}].",
            owner,
            offset,
            show(&entry.mirror.items),
            show(&own.items)
        );
        entry.reseed(&own);
    }

    // A staged restore is offered when this bag is new to the registry, when
    // the game has just written it — the copy of a save landing — and once
    // regardless, so a load whose six equal what was already showing is not
    // missed. Never otherwise. Between those moments the game's bag holds
    // only what this mod last published, so a match means nothing, and an
    // application then rebuilt the window at the record's position while the
    // view still showed another: reading that view back put six stale slots
    // over the record, and a scrolled partner lost everything she carried.
    if apply_staged(entry, &own, is_new || changed) {
        entry.publish_after_restore(&own);
    } else {
        if !set_aside.is_empty() {
            log_warn!(
                "Bag +0x{:02X}: the game rewrote its six slots and no side record \
                 answered for it, so {} item(s) kept outside the window are gone: [{}].",
                offset,
                set_aside.len(),
                show(&set_aside)
            );
        }

        entry.settle();
    }

    entry.publish_to(own_ptr);
    entry.report();

    entry.view
}

/// Forgets every store.
///
/// The object a store is keyed on is freed and rebuilt on a new game or a load.
/// Keeping one keyed on a stale address would hand a character's items to
/// whatever is allocated there next.
///
/// The views themselves are not freed, and cannot be: the game holds their
/// addresses. Dropping the entries only drops this mod's claim on them.
pub fn forget_all() {
    if let Ok(mut registry) = REGISTRY.lock() {
        let count = registry.entries.len();
        registry.entries.clear();
        if count == 0 {
            // The game importing its save file reaches here twenty times
            // with nothing registered; that is not worth twenty lines.
            log_debug!("Dropped 0 store(s).");
        } else {
            log_info!("Dropped {count} store(s).");
        }
    }
}

/// The state of this module's locks, for the hang report.
pub fn lock_states() -> [(&'static str, &'static str); 2] {
    use crate::debug::hang::describe_lock;
    [
        ("registry", describe_lock(&REGISTRY)),
        ("staged restores", describe_lock(&PENDING)),
    ]
}

/// Scrolls every store by `rows` rows of two.
///
/// Every store moves together rather than only the panel being looked at. The
/// panels sit side by side, so moving both shows the same rows of each, and it
/// sidesteps a question the game has not answered yet: which character a given
/// panel belongs to. Getting that wrong would scroll the other character's
/// inventory, which is worse than scrolling both.
///
/// The view is refreshed here rather than waiting for the next accessor call,
/// so a scroll is visible on the very next frame.
///
/// Returns how many stores actually moved.
pub fn scroll_all(rows: i32) -> usize {
    let Ok(mut registry) = REGISTRY.lock() else {
        return 0;
    };

    let mut moved = 0;

    for entry in registry.entries.iter_mut() {
        // Take in whatever the game wrote before moving, or the slots currently
        // on screen would be lost.
        let mut bag = entry.read_view();
        entry.window.read_from(&bag);

        if !entry.window.scroll_rows(rows) {
            continue;
        }

        entry.window.write_into(&mut bag);
        entry.write_view(&bag);
        moved += 1;
    }

    moved
}

/// Whether the bag at `offset` is showing the last slots it has.
pub fn at_the_end(offset: usize) -> bool {
    let Ok(registry) = REGISTRY.lock() else {
        return false;
    };

    registry
        .entries
        .iter()
        .find(|entry| entry.offset == offset)
        .is_some_and(|entry| entry.window.position() >= entry.window.max_position())
}

// --- Holding a row still for the inventory's two-item actions ---

/// Runs `action` on every store at bag offset `offset`, through the usual
/// read-back and publish, and reports whether any store was found.
fn with_offset(offset: usize, mut action: impl FnMut(&mut Window)) -> bool {
    let Ok(mut registry) = REGISTRY.lock() else {
        return false;
    };

    let mut found = false;

    for entry in registry.entries.iter_mut().filter(|e| e.offset == offset) {
        let mut bag = entry.read_view();
        entry.window.read_from(&bag);
        action(&mut entry.window);
        entry.window.write_into(&mut bag);
        entry.write_view(&bag);
        found = true;
    }

    found
}

/// Scrolls only the store at bag offset `offset` by `rows`; wraps to the
/// first slot for a large negative `rows`. Reports whether it moved.
pub fn scroll_offset(offset: usize, rows: i32) -> bool {
    let mut moved = false;
    with_offset(offset, |window| moved |= window.scroll_rows(rows));
    moved
}

/// Holds the visible row `visible_row` of the bag at `offset` in place.
pub fn pin_row(offset: usize, visible_row: usize) -> bool {
    with_offset(offset, |window| window.pin_row(visible_row))
}

/// Releases the held row of the bag at `offset`, keeping visible slot `keep`
/// showing what it shows now where possible. Answers the slot that is in now.
pub fn unpin(offset: usize, keep: Option<usize>) -> Option<usize> {
    let mut now = None;
    with_offset(offset, |window| now = window.unpin(keep));
    now
}

/// The item showing in visible slot `slot` of the bag at `offset`.
///
/// Out of the bag the game was handed, not out of the store: what the game
/// has written there this frame reaches the store only the next time it asks
/// for the bag.
pub fn item_in_view(offset: usize, slot: usize) -> Option<Item> {
    let registry = REGISTRY.lock().ok()?;

    let entry = registry.entries.iter().find(|e| e.offset == offset)?;
    entry.read_view().items.get(slot).copied()
}

/// Brings every store's window back onto its equipped item, if it left it.
pub fn keep_equipped_visible_all() {
    if let Ok(mut registry) = REGISTRY.lock() {
        for entry in registry.entries.iter_mut() {
            entry.sync_for_the_world();
        }
    }
}

/// Which part of its store each bag is showing, by address; see
/// `Window::rows_shown`.
pub fn rows_shown() -> Vec<(usize, [Option<usize>; ROWS])> {
    match REGISTRY.lock() {
        Ok(registry) => registry
            .entries
            .iter()
            .map(|entry| (entry.owner + entry.offset, entry.window.rows_shown()))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Where each store's window sits, and what it is showing, for logging.
pub fn positions() -> Vec<(usize, usize, usize, usize)> {
    match REGISTRY.lock() {
        Ok(registry) => registry
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.owner + entry.offset,
                    entry.window.position(),
                    entry.window.store().capacity(),
                    entry.window.store().count_empty(),
                )
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

// --- Surviving a save and a reload ---

/// Every store as it stands, for writing to the side file.
///
/// Called as the game starts filling a save slot, before it copies its own
/// bags into it (`0x004DDDD0`, called at `0x006138D6`; this runs at
/// `0x006136D9`). Those bags are brought up to date here. They hold what the
/// view held the last time the game asked for it, and the game goes on
/// writing into the view after that: a shot takes a round out
/// (`0x004DB9C0`), a reload or a Combine tidies the six up (`0x004DA9D0`).
/// With one character alone nothing may ask for them again before a save
/// made on the spot. The save then held one version of the six and the
/// record another, the two did not match on load, and everything outside the
/// window was dropped.
pub fn snapshot() -> Vec<(usize, usize, Vec<Item>)> {
    let Ok(mut registry) = REGISTRY.lock() else {
        return Vec::new();
    };

    let mut stores: Vec<(usize, usize, Vec<Item>)> = registry
        .entries
        .iter_mut()
        .map(|entry| {
            // Take in whatever the game has written since the last accessor
            // call, so what goes into the file is what the player has now,
            // and hand the game the same six to save.
            entry.settle();
            if entry.own_is_ours() {
                // Safety: the bag was just read there, through the guarded
                // path, and it is the one this mod last wrote.
                unsafe { entry.publish_to((entry.owner + entry.offset) as *mut Bag) };
            }

            // The game's own bag is what the record will be matched against
            // on load. So the position recorded is wherever those six sit in
            // the store, whatever the window says.
            //
            // Read through the guarded path: an entry can outlive its owner
            // if the game freed the object without a load in between, and a
            // raw read of freed memory is a fault this mod must not cause.
            // With nothing readable there, the window position stands.
            let items = entry.window.store().as_slice().to_vec();
            let position = read_bag_guarded(entry.owner + entry.offset)
                .and_then(|saved| {
                    matching_position(&items, entry.window.position(), &saved.items)
                })
                .unwrap_or(entry.window.position());

            (entry.offset, position, items)
        })
        .collect();

    carry_unseen(&mut stores);
    stores
}

/// Everything the two characters carry, as far as anything here can say: the
/// stores with what the game last wrote into their views, the game's own two
/// bags inside `owner`, and the records still waiting for a bag to be asked
/// for. `None` when any of it could not be read.
///
/// An item can be in the answer more than once, and one that has just left a
/// bag may still be. It is for telling whether an item is gone, and there the
/// mistake that costs nothing is to say it is not.
pub fn carried(owner: usize) -> Option<Vec<Item>> {
    let mut carried = Vec::new();
    let mut all_of = |bag: Bag| {
        carried.extend(bag.items);
        carried.push(bag.personal_item);
    };

    for offset in crate::hook::accessor::BAG_OFFSETS {
        all_of(read_bag_guarded(owner + offset)?);
    }

    let registry = REGISTRY.lock().ok()?;
    registry.entries.iter().for_each(|entry| all_of(entry.read_view()));
    carried.extend(registry.entries.iter().flat_map(|entry| entry.window.items_out_of_view()));
    drop(registry);

    let pending = PENDING.lock().ok()?;
    carried.extend(
        pending
            .iter()
            .filter(|staged| !staged.applied)
            .flat_map(|staged| staged.restore.items.iter().copied()),
    );

    Some(carried)
}

/// Puts `item` in the store behind `view`, if there is room for it.
pub fn give(view: *const Bag, item: Item) -> bool {
    with_view(view, |window| window.receive(item)).unwrap_or(false)
}

/// Adds the records still waiting for a bag nobody has asked about.
///
/// A character who is not in the party has no bag as far as the accessors are
/// concerned: the partner's answers null while there is no partner. The
/// record loaded for that character then sits staged, unapplied, with no
/// store to snapshot — and a save written from the live stores alone would
/// replace the slot's record with one that no longer mentions them. Every
/// item they carried outside the game's six was lost that way, at the first
/// save after a load made while the two were apart.
///
/// The record is carried exactly as it was loaded. The game's own bag for
/// that character has not been touched through this mod either, so the six
/// the game is about to save are the six the record was written against.
///
/// Every such record is carried, not one per bag: a file can hold two for the
/// same offset, and on load each is tried against the game's six. Keeping
/// only the first would keep whichever happened to be written first, which
/// is as likely to be the stale one.
fn carry_unseen(stores: &mut Vec<(usize, usize, Vec<Item>)>) {
    let Ok(pending) = PENDING.lock() else {
        return;
    };

    // Only a live store speaks for its bag. What this loop adds must not
    // count, or the second record for an offset would be shut out by the
    // first.
    let live: Vec<usize> = stores.iter().map(|(offset, _, _)| *offset).collect();

    for staged in pending.iter().filter(|staged| !staged.applied) {
        let restore = &staged.restore;

        if live.contains(&restore.offset) {
            continue;
        }

        log_info!(
            "Bag +0x{:02X} has not been asked for since the load; its record is \
             carried into this save as it was.",
            restore.offset
        );
        stores.push((restore.offset, restore.position, restore.items.clone()));
    }
}

/// A copy of the bag at `at`, or `None` if that memory is not readable.
fn read_bag_guarded(at: usize) -> Option<Bag> {
    let mut bytes = [0u8; std::mem::size_of::<Bag>()];
    if !crate::debug::memory::read(at, &mut bytes) {
        return None;
    }
    // Safety: `Bag` is `repr(C)` of plain integers, so any 64 bytes are a
    // valid value, and the copy is aligned by being read into a local.
    Some(unsafe { std::ptr::read_unaligned(bytes.as_ptr() as *const Bag) })
}

/// Where in `items` the six `saved` slots sit, if anywhere.
///
/// The recorded position is tried first. Then every other position the
/// window could rest at, except that six empty slots only count at the
/// recorded position: an empty page would otherwise match any empty bag, and
/// hand one save's items to another.
pub fn matching_position(items: &[Item], recorded: usize, saved: &[Item]) -> Option<usize> {
    let six_at = |position: usize| -> Vec<Item> {
        (0..BAG_SIZE)
            .map(|slot| items.get(position + slot).copied().unwrap_or(Item::EMPTY))
            .collect()
    }
;

    if six_at(recorded)[..] == saved[..] {
        return Some(recorded);
    }

    if saved.iter().all(|item| item.is_empty()) {
        return None;
    }

    (0..=items.len().saturating_sub(BAG_SIZE))
        .step_by(2)
        .find(|&position| six_at(position)[..] == saved[..])
}

/// What is waiting to be put back once the game has finished loading.
///
/// A load cannot be answered on the spot. The game copies the save into its own
/// bags after the moment this mod hears about it, and whatever this mod wrote
/// first would be overwritten. So the restore waits here, and is applied on the
/// far side of the reseed that copy triggers.
static PENDING: Mutex<Vec<Staged>> = Mutex::new(Vec::new());

/// Whether `PENDING` might hold anything, so the accessor path can skip the
/// lock entirely. The accessor runs at least once per drawn frame for the whole
/// session, and something is staged for seconds after a load at most.
static PENDING_ANY: AtomicBool = AtomicBool::new(false);

/// How long a staged restore keeps trying once its bag has been looked at.
///
/// The gap being bridged is the game copying the save into its bags, which
/// takes a loading screen. A record that has not matched by the end of this is
/// from some other save, and holding it longer only gives it chances to match
/// the live inventory by coincidence and overwrite it with stale items.
///
/// The clock starts at the first offer, not at the load. A record whose bag
/// nobody has asked for is not failing to match — it has not been compared
/// with anything. That is the partner's record for as long as the partner is
/// out of the party, which can be an hour of play; counting from the load
/// threw it away after a minute, and the partner came back with six slots.
const STAGED_LIFETIME: Duration = Duration::from_secs(60);

pub struct Restore {
    pub offset: usize,
    /// Where the six the game saved sit in `items`, as recorded.
    pub position: usize,
    pub items: Vec<Item>,
}

/// One staged restore, and what has happened to it so far.
struct Staged {
    restore: Restore,
    /// When this record gives up. Unset until it is first offered to a bag.
    expires: Option<Instant>,
    /// Applied once already. Kept rather than removed: an application before
    /// the game finished copying the save in is overwritten by the reseed that
    /// copy causes, and the answer to that is applying again, not having
    /// consumed the record.
    applied: bool,
    /// Offered to a bag at least once. The first offer is unconditional;
    /// later ones need the game to have written the bag.
    offered: bool,
}

/// Holds a restore until the game has loaded.
pub fn stage(restores: Vec<Restore>) {
    if let Ok(mut pending) = PENDING.lock() {
        log_info!("{} store(s) staged for restoring after the load.", restores.len());
        *pending = restores
            .into_iter()
            .map(|restore| Staged {
                restore,
                expires: None,
                applied: false,
                offered: false,
            })
            .collect();
        PENDING_ANY.store(!pending.is_empty(), Ordering::Release);
    }
}

/// Drops anything staged, for a load that turned out not to happen.
pub fn discard_staged() {
    if let Ok(mut pending) = PENDING.lock() {
        pending.clear();
        PENDING_ANY.store(false, Ordering::Release);
    }
}

/// Puts a staged store back, if this bag is one that was waiting for it.
///
/// Called from `view_for` while something is staged. It widens the store back
/// to everything the side file recorded, but only once the six slots the
/// game's bag holds are found in the record — that is what says the game has
/// actually finished copying this save in. Returns whether it did.
///
/// `bag_changed` says the game wrote the bag since the last publish. A record
/// is offered on its first chance regardless, and after that only when the
/// bag changed: in between, the bag holds what this mod published, and a
/// match against that is an echo, not the save arriving.
///
/// Deliberate choices, each covering a failure that was found by review or
/// in play:
///
/// - Every candidate at this offset is tried, not just the first. A file can
///   hold two records for `+0x20`, and the stale one must not shadow the live
///   one.
/// - The six are looked for at every position, not only the recorded one.
///   The recorded position and what the game actually saved once disagreed,
///   and twelve items sat unreachable in the file for it.
/// - A restore that matches is applied but kept. The match can happen *before*
///   the game copies the save in — the load hook runs early, and six empty
///   slots match six empty slots — and the copy then reseeds the store,
///   undoing the application. The kept record matches again afterwards, and
///   the second application is the one that lasts.
/// - A record expires `STAGED_LIFETIME` after it was first offered. A record
///   from some other save never matches during the load, but the live
///   inventory drifts, and given forever it would eventually coincide — and
///   be overwritten with stale items mid-session. One that was never offered
///   waits for as long as it takes its bag to be asked for.
/// - That holds for a record first offered an hour after its load, too: it
///   is kept for the same minute once applied. Dropping it at once would
///   close a narrow chance of a second application returning something the
///   player has just taken out of that bag. It would also remove the only
///   thing that puts the extra slots back if the game rewrites the bag in
///   the moments after the two meet again, which is the loss this exists to
///   prevent. The duplicate is the cheaper mistake.
/// - Every candidate for the bag has its first offer in the same look, even
///   when an earlier one matched. Left unoffered, the next would be compared
///   a look later against the six the first one published, and replace it.
fn apply_staged(entry: &mut Entry, restored: &Bag, bag_changed: bool) -> bool {
    if !PENDING_ANY.load(Ordering::Acquire) {
        return false;
    }

    let Ok(mut pending) = PENDING.lock() else {
        return false;
    };

    let mut applied = false;
    let now = Instant::now();

    pending.retain(|staged| {
        let keep = staged.expires.is_none_or(|at| now < at);

        if !keep && !staged.applied {
            log_warn!(
                "The side record for bag +0x{:02X} never matched the loaded save; \
                 its {} item(s) were not restored.",
                staged.restore.offset,
                staged.restore.items.len()
            );
        }

        keep
    });

    for staged in pending
        .iter_mut()
        .filter(|staged| staged.restore.offset == entry.offset)
    {
        if !bag_changed && staged.offered {
            continue;
        }

        if !staged.offered {
            staged.offered = true;
            staged.expires = Some(now + STAGED_LIFETIME);
        }

        // One record per bag per look; the rest have now been offered too.
        if applied {
            continue;
        }

        let restore = &staged.restore;
        let Some(position) =
            matching_position(&restore.items, restore.position, &restored.items)
        else {
            // Offered only when the bag is new or the game wrote it, so this
            // is a handful of lines per load, and the one that explains a
            // restore that never happened: what the game loaded against what
            // the file remembered.
            log_info!(
                "Record for bag +0x{:02X} does not match yet: the game's six are [{}], \
                 the record holds [{}] with the saved six recorded at slot {}.",
                restore.offset,
                show(&restored.items),
                show(&restore.items),
                restore.position + 1
            );
            continue;
        };

        let configured = entry.window.store().capacity();

        entry.window = Window::with_items(configured, &restore.items, position);

        let rebuilt = entry.window.store().capacity();
        if rebuilt > configured {
            log_warn!(
                "The record for bag +0x{:02X} has items past slot {configured}; \
                 keeping {rebuilt} slots so none is lost.",
                restore.offset
            );
        }

        if !staged.applied {
            staged.applied = true;
            log_info!(
                "Bag +0x{:02X} restored to {} slots from the side file, the saved six at slot {}.",
                restore.offset,
                entry.window.store().capacity(),
                position + 1
            );
        }

        applied = true;
    }

    PENDING_ANY.store(!pending.is_empty(), Ordering::Release);
    applied
}

/// Item ids as the log shows them, empties as dots.
fn show(items: &[Item]) -> String {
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

/// The items a store holds, for logging.
pub fn contents(index: usize) -> Vec<Item> {
    match REGISTRY.lock() {
        Ok(registry) => registry
            .entries
            .get(index)
            .map(|entry| entry.window.store().as_slice().to_vec())
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// Runs `action` against the store behind a view the game was given.
///
/// Returns `None` when the pointer is not one of ours, which happens whenever
/// the game reached a bag by a route this mod does not intercept. The caller
/// then falls back to the bag itself rather than guessing.
pub fn with_view<R>(view: *const Bag, action: impl FnOnce(&mut Window) -> R) -> Option<R> {
    let mut registry = REGISTRY.lock().ok()?;

    let index = registry
        .entries
        .iter()
        .position(|entry| std::ptr::eq(entry.view as *const Bag, view))?;

    let entry = &mut registry.entries[index];

    let mut bag = entry.read_view();
    entry.window.read_from(&bag);
    let result = action(&mut entry.window);
    entry.window.write_into(&mut bag);
    entry.write_view(&bag);

    Some(result)
}

/// Slots the game can see at once, re-exported so callers do not reach past
/// this module for it.
pub const VISIBLE_SLOTS: usize = BAG_SIZE;

/// Where a search that found something leaves the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rest {
    /// Showing what was found. The answer is a slot number, and whoever asked
    /// is about to use it to reach into the six slots it can see: putting the
    /// window back would invalidate the very number just returned.
    OnTheFind,
    /// Where it was. Whoever asked only wanted to know whether there is one.
    WhereItWas,
}

/// Shows the window at each position in turn until `ask` is satisfied.
///
/// This exists because the game answers "is this item in the bag" by walking
/// six slots, and six slots is all it can be shown. Rather than reimplement
/// what counts as a match — which covers item types, the personal slot and
/// several special ids — the window is moved and the game's own answer is
/// taken. Slower on a miss, and exactly as correct as the original.
///
/// Returns `None` when the pointer is not one of ours, or when no position
/// satisfied `ask`; the window is then back where it started.
pub fn probe_positions(view: *mut Bag, rest: Rest, mut ask: impl FnMut() -> i32) -> Option<i32> {
    let mut registry = REGISTRY.lock().ok()?;

    let index = registry
        .entries
        .iter()
        .position(|entry| std::ptr::eq(entry.view as *const Bag, view))?;

    let entry = &mut registry.entries[index];

    let mut bag = entry.read_view();
    entry.window.read_from(&bag);

    let started_at = entry.window.position();
    let candidates: Vec<usize> = entry.window.positions().collect();
    let mut found = None;

    for position in candidates {
        entry.window.set_position(position);
        entry.window.write_into(&mut bag);
        entry.write_view(&bag);

        // The game reads the view we just published. Holding the lock across
        // it is safe because nothing it runs is hooked: `Bag::find_item` at
        // 0x004DB130 calls only the item-kind lookup 0x004DD4D0, its two
        // searches 0x004DBD60 and 0x004DBDB0, the assert, and the leaf
        // 0x0059B8D0. See docs/game-internals.md, "Searching the bag".
        let answer = ask();

        if answer >= 0 && rest == Rest::OnTheFind {
            return Some(answer);
        }

        // Whatever the game left in the view during the search is its business
        // and not a change to record, so the bag is re-read rather than kept.
        bag = entry.read_view();

        if answer >= 0 {
            found = Some(answer);
            break;
        }
    }

    entry.window.set_position(started_at);
    entry.window.write_into(&mut bag);
    entry.write_view(&bag);

    found
}

/// Sends every window back to the first slot.
///
/// Used to wrap around at the end of the list. Scrolling only downwards keeps
/// the binding out of the way of what the game already does with "up" on the
/// top row, which is to move to the tabs above the panel.
pub fn rewind_all() -> usize {
    let Ok(mut registry) = REGISTRY.lock() else {
        return 0;
    };

    let mut moved = 0;

    for entry in registry.entries.iter_mut() {
        let mut bag = entry.read_view();
        entry.window.read_from(&bag);

        if entry.window.position() == 0 {
            continue;
        }

        entry.window.reset();
        entry.window.write_into(&mut bag);
        entry.write_view(&bag);
        moved += 1;
    }

    moved
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn item(id: i32) -> Item {
        Item { id, count: 1 }
    }

    fn store(ids: &[i32]) -> Vec<Item> {
        ids.iter()
            .map(|&id| if id == 0 { Item::EMPTY } else { item(id) })
            .collect()
    }

    #[test]
    fn the_recorded_position_wins_when_it_fits() {
        let items = store(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let saved = store(&[5, 6, 7, 8, 9, 10]);

        assert_eq!(matching_position(&items, 4, &saved), Some(4));
    }

    /// The file said position 4; the game had saved the first six.
    #[test]
    fn the_saved_six_are_found_wherever_they_sit() {
        let items = store(&[5, 180, 3, 2, 59, 32, 33, 57, 14, 55, 0, 0]);
        let saved = store(&[5, 180, 3, 2, 59, 32]);

        assert_eq!(matching_position(&items, 4, &saved), Some(0));
    }

    #[test]
    fn six_empty_slots_only_match_the_recorded_position() {
        let items = store(&[1, 2, 3, 4, 5, 6, 0, 0, 0, 0, 0, 0]);
        let empty = vec![Item::EMPTY; BAG_SIZE];

        assert_eq!(matching_position(&items, 6, &empty), Some(6));
        assert_eq!(matching_position(&items, 0, &empty), None);
    }

    #[test]
    fn a_different_save_matches_nowhere() {
        let items = store(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let saved = store(&[9, 9, 9, 9, 9, 9]);

        assert_eq!(matching_position(&items, 0, &saved), None);
    }

    // --- The registry itself, against a stand-in for the game's object ---
    //
    // These go through `view_for`, the same path an accessor takes, with a
    // block of memory playing the object that holds the two bags. The
    // registry and the staging are process-wide, so the tests that touch
    // them take turns.

    static SERIAL: Mutex<()> = Mutex::new(());

    /// Takes the turn. Held for the length of a test that touches the
    /// registry, in this module or any other.
    pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) const FIRST: usize = 0x20;
    pub(crate) const SECOND: usize = 0x60;

    /// Big enough for a bag at `+0x60`, aligned like the game's object.
    #[repr(C, align(4))]
    struct Owner([u8; 0xA0]);

    /// Starts from nothing staged and nothing registered, and hands back the
    /// address of a fresh stand-in object. Leaked on purpose: the registry
    /// keeps addresses, exactly as it does in the game.
    pub(crate) fn fresh_owner() -> usize {
        discard_staged();
        forget_all();
        set_capacity(12);
        Box::into_raw(Box::new(Owner([0; 0xA0]))) as usize
    }

    /// Puts six items in the game's own bag, as a load copying a save in does.
    pub(crate) fn game_writes(owner: usize, offset: usize, ids: &[i32]) {
        let mut items = [Item::EMPTY; BAG_SIZE];
        for (slot, &id) in ids.iter().enumerate() {
            if id != 0 {
                items[slot] = item(id);
            }
        }

        let bag = Bag {
            unknown00: 0,
            items,
            personal_item: Item::EMPTY,
            equipped_index: -1,
        };

        unsafe { write((owner + offset) as *mut Bag, &bag) };
    }

    /// The bag the game would be handed, asked the way an accessor asks.
    pub(crate) fn view_of(owner: usize, offset: usize) -> *mut Bag {
        unsafe { view_for(owner, offset) }
    }

    /// The game writes into the six between two looks at the bag. What is in
    /// view is what it wrote, before the store has heard of it.
    #[test]
    fn what_is_in_view_is_what_the_game_sees() {
        let _turn = serial();
        let owner = fresh_owner();
        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        let view = view_of(owner, FIRST);
        with_view(view, |window| window.scroll_rows(1));

        assert_eq!(item_in_view(FIRST, 0), Some(item(3)));
        unsafe { (*view).items[0] = item(9) };

        assert_eq!(item_in_view(FIRST, 0), Some(item(9)));
        assert_eq!(item_in_view(FIRST, BAG_SIZE), None);
        assert_eq!(item_in_view(SECOND, 0), None);
    }

    /// The two scroll together from wherever each was left, so one is through
    /// before the other, and each answers for itself.
    #[test]
    fn each_bag_says_when_it_has_no_more_to_show() {
        let _turn = serial();
        let owner = fresh_owner();
        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        game_writes(owner, SECOND, &[1, 2, 3, 4, 5, 6]);
        with_view(view_of(owner, FIRST), |window| window.set_position(4));
        view_of(owner, SECOND);
        assert!(!at_the_end(FIRST));

        assert_eq!(scroll_all(1), 2);
        assert!(at_the_end(FIRST));
        assert!(!at_the_end(SECOND));

        // Only the second has anywhere to go now.
        assert_eq!(scroll_all(1), 1);
        assert!(at_the_end(FIRST));
        assert!(!at_the_end(SECOND));

        rewind_all();
        assert!(!at_the_end(FIRST));

        forget_all();
        assert!(!at_the_end(FIRST), "a bag nobody has asked for");
    }

    /// What the store behind a bag holds, asked the way an accessor asks.
    fn store_ids(owner: usize, offset: usize) -> Vec<i32> {
        let view = view_of(owner, offset);
        with_view(view, |window| {
            window.store().as_slice().iter().map(|item| item.id).collect()
        })
        .unwrap_or_default()
    }

    fn record(offset: usize, ids: &[i32]) -> Restore {
        Restore {
            offset,
            position: 0,
            items: store(ids),
        }
    }

    /// Moves every running clock forward, as if `by` had passed.
    fn time_passes(by: Duration) {
        let mut pending = PENDING.lock().unwrap();
        for staged in pending.iter_mut() {
            staged.expires = staged.expires.map(|at| at - by);
        }
    }

    fn staged_offsets() -> Vec<usize> {
        let pending = PENDING.lock().unwrap();
        pending.iter().map(|staged| staged.restore.offset).collect()
    }

    /// The report this exists for: the two are apart, the save is loaded, and
    /// the partner's bag is not asked for until they meet again an hour
    /// later. The record used to be dropped a minute after the load.
    #[test]
    fn a_record_waits_for_a_bag_nobody_has_asked_for() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        game_writes(owner, SECOND, &[11, 12, 13, 14, 15, 16]);

        stage(vec![
            record(FIRST, &[1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]),
            record(SECOND, &[11, 12, 13, 14, 15, 16, 17, 18, 19, 0, 0, 0]),
        ]);

        // Only the played character's bag is asked for.
        assert_eq!(store_ids(owner, FIRST)[..8], [1, 2, 3, 4, 5, 6, 7, 8]);

        // Far longer than the lifetime goes by, with that bag asked for all
        // the while, which is what runs the expiry.
        time_passes(STAGED_LIFETIME * 60);
        store_ids(owner, FIRST);

        // The partner is back, and so is everything they carried.
        assert_eq!(
            store_ids(owner, SECOND)[..9],
            [11, 12, 13, 14, 15, 16, 17, 18, 19]
        );
    }

    /// The protection the lifetime was written for still holds: a record that
    /// was compared and did not match is gone a minute later, and cannot
    /// overwrite an inventory that drifts into matching it.
    #[test]
    fn a_record_that_was_offered_and_did_not_match_still_expires() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[1, 2, 3, 0, 0, 0]);
        stage(vec![record(FIRST, &[9, 9, 9, 9, 9, 9, 7, 8, 0, 0, 0, 0])]);

        assert_eq!(store_ids(owner, FIRST)[..6], [1, 2, 3, 0, 0, 0]);
        assert_eq!(staged_offsets(), [FIRST]);

        time_passes(STAGED_LIFETIME * 2);
        store_ids(owner, FIRST);
        assert!(staged_offsets().is_empty());

        // The game's six now coincide with the stale record. Nothing comes
        // back from it.
        game_writes(owner, FIRST, &[9, 9, 9, 9, 9, 9]);
        let ids = store_ids(owner, FIRST);
        assert_eq!(ids[..6], [9, 9, 9, 9, 9, 9]);
        assert!(ids[6..].iter().all(|&id| id == 0));
    }

    /// Saving while the two are apart. The live stores alone used to be
    /// written, which erased the absent character from the slot's record.
    #[test]
    fn a_save_carries_the_record_of_a_bag_not_seen_since_the_load() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        game_writes(owner, SECOND, &[11, 12, 13, 14, 15, 16]);

        let partner = [11, 12, 13, 14, 15, 16, 17, 18, 19, 0, 0, 0];
        stage(vec![
            record(FIRST, &[1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]),
            record(SECOND, &partner),
        ]);

        store_ids(owner, FIRST);

        let saved = snapshot();
        assert_eq!(saved.len(), 2);

        let (_, position, items) = saved
            .iter()
            .find(|(offset, _, _)| *offset == SECOND)
            .expect("the absent character's record is carried");
        assert_eq!(*position, 0);
        assert_eq!(*items, store(&partner));

        // Once the bag is live again it is written from the store, once,
        // and the store is the whole record, not the game's six.
        assert_eq!(store_ids(owner, SECOND), partner);
        let saved = snapshot();
        assert_eq!(saved.len(), 2);

        let live: Vec<_> = saved.iter().filter(|(offset, _, _)| *offset == SECOND).collect();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].2, store(&partner));
    }

    /// A file can hold two records for one bag. Both are tried on load, so
    /// both have to survive a save made while that bag is not being asked
    /// for; carrying only the first kept whichever was written first.
    #[test]
    fn every_record_of_an_unseen_bag_is_carried() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);

        let stale = [91, 92, 93, 94, 95, 96, 97, 0, 0, 0, 0, 0];
        let current = [11, 12, 13, 14, 15, 16, 17, 18, 0, 0, 0, 0];
        stage(vec![
            record(FIRST, &[1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]),
            record(SECOND, &stale),
            record(SECOND, &current),
        ]);

        store_ids(owner, FIRST);

        let carried: Vec<Vec<Item>> = snapshot()
            .into_iter()
            .filter(|(offset, _, _)| *offset == SECOND)
            .map(|(_, _, items)| items)
            .collect();

        assert_eq!(carried, [store(&stale), store(&current)]);
    }

    /// Around the load an applied record is kept: the game copies the save
    /// in after the first match, and the record is what answers the reseed
    /// that copy causes.
    #[test]
    fn an_applied_record_answers_the_copy_that_follows() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        stage(vec![record(FIRST, &[1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0])]);

        assert_eq!(store_ids(owner, FIRST)[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
        store_ids(owner, FIRST);
        assert_eq!(staged_offsets(), [FIRST]);

        // The copy lands: the game's bag is rewritten behind the mod's back,
        // first with something else and then with the save's six.
        game_writes(owner, FIRST, &[1, 2, 3, 0, 0, 0]);
        assert!(store_ids(owner, FIRST)[6..].iter().all(|&id| id == 0));

        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(store_ids(owner, FIRST)[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    /// Two records for one bag, both matching. The first wins and stays the
    /// winner; the second used to be compared a look later against what the
    /// first had published, and take its place.
    #[test]
    fn a_second_matching_record_does_not_replace_the_first_a_look_later() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[1, 2, 3, 4, 5, 6]);
        stage(vec![
            record(FIRST, &[1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]),
            record(FIRST, &[1, 2, 3, 4, 5, 6, 9, 10, 0, 0, 0, 0]),
        ]);

        assert_eq!(store_ids(owner, FIRST)[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(store_ids(owner, FIRST)[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(store_ids(owner, FIRST)[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    /// The partner comes back carrying something else than the record
    /// remembers. Nothing is restored, the live store is what a save writes,
    /// and the record that did not match is not carried beside it.
    #[test]
    fn a_bag_that_changed_while_away_is_saved_as_it_is() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, SECOND, &[21, 22, 0, 0, 0, 0]);
        stage(vec![record(SECOND, &[11, 12, 13, 14, 15, 16, 17, 0, 0, 0, 0, 0])]);

        let ids = store_ids(owner, SECOND);
        assert_eq!(ids[..6], [21, 22, 0, 0, 0, 0]);
        assert!(ids[6..].iter().all(|&id| id == 0));

        let saved = snapshot();
        let partner: Vec<_> = saved.iter().filter(|(offset, _, _)| *offset == SECOND).collect();
        assert_eq!(partner.len(), 1);
        assert_eq!(partner[0].2[..2], store(&[21, 22])[..]);
    }

    // --- What the inventory screen does with a slot number it kept ---

    const HANDGUN: i32 = 3;
    const HOOKSHOT: i32 = 104;
    const TAIL: i32 = 180;

    /// The game's "clear this slot" (`0x004DB270`), on the bag it was handed.
    fn game_clears(view: *mut Bag, slot: usize) {
        unsafe {
            let mut bag = read(view);
            bag.items[slot] = Item::EMPTY;
            if bag.equipped_index == slot as i32 {
                bag.equipped_index = -1;
            }
            write(view, &bag);
        }
    }

    fn id_at(view: *mut Bag, slot: usize) -> i32 {
        unsafe { read(view) }.items[slot].id
    }

    /// The report: "I lost a hookshot", "Rebecca loses pistol for some
    /// reason". The player scrolls to the second page and leaves an item on
    /// the floor. The game asks "leave this here?" in phase 9 and puts the
    /// item down in phase 10, from the slot number it kept. The mod took
    /// phase 9 for the screen closing and brought the window back to the
    /// weapon, so what went to the floor was whatever sat at the same place
    /// on the weapon's page.
    #[test]
    fn leaving_an_item_leaves_the_one_that_was_chosen() {
        let _turn = serial();
        let owner = fresh_owner();
        let mut menu = crate::hook::panel::tests::FakeMenu::new();

        game_writes(owner, FIRST, &[HANDGUN, 0x10, HOOKSHOT, TAIL, 0x30, 0x31]);
        unsafe {
            let own = (owner + FIRST) as *mut Bag;
            let mut bag = read(own);
            bag.equipped_index = 0;
            write(own, &bag);
        }
        with_view(view_of(owner, FIRST), |window| {
            for (index, id) in (6..12).zip([0x40, 0x41, 0x42, 0x43, 0x44, 0x45]) {
                window.store_mut().set(index, item(id));
            }
        });

        // Browsing, scrolled to the second page, on the third slot.
        menu.phase(2);
        menu.cursor(2);
        with_view(view_of(owner, FIRST), |window| window.set_position(6));

        menu.phase(6);
        assert_eq!(id_at(view_of(owner, FIRST), 2), 0x42);

        // "Leave this here?" stays up for as long as the player takes.
        menu.phase(9);
        assert_eq!(id_at(view_of(owner, FIRST), 2), 0x42);
        assert_eq!(id_at(view_of(owner, FIRST), 2), 0x42);

        // Yes. The game reads the slot again and clears it.
        menu.phase(10);
        let view = view_of(owner, FIRST);
        assert_eq!(id_at(view, 2), 0x42);
        game_clears(view, 2);

        menu.phase(2);
        let left = store_ids(owner, FIRST);
        assert!(!left.contains(&0x42), "the item chosen is the one put down");
        assert_eq!(left[..4], [HANDGUN, 0x10, HOOKSHOT, TAIL]);
    }

    /// "Rebecca loses pistol for some reason", the other half. An item used on
    /// its spot from the second page closes the screen without going through
    /// "Exit", and taking an item after a look at "Use" does the same. As it
    /// closes the game asks for the weapon in hand (`0x005D7FA0`), by its slot
    /// among the six, and puts away what is not there.
    #[test]
    fn the_weapon_stays_in_hand_however_the_screen_was_left() {
        use crate::hook::panel::tests::{FakeMenu, BACK_TO_THE_WORLD};

        let _turn = serial();
        let (taking, fading, gone) = (2, 6, 7);

        for (screen, closing) in [(fading, BACK_TO_THE_WORLD), (gone, BACK_TO_THE_WORLD), (taking, 0)] {
            let owner = fresh_owner();
            let mut menu = FakeMenu::new();

            game_writes(owner, FIRST, &[HANDGUN, 0x10, 0x11, 0x12, 0x13, 0x14]);
            unsafe {
                let own = (owner + FIRST) as *mut Bag;
                let mut bag = read(own);
                bag.equipped_index = 0;
                write(own, &bag);
            }

            // On the second page, with the submenu up.
            menu.phase(6);
            view_of(owner, FIRST);
            with_view(view_of(owner, FIRST), |window| window.set_position(6));
            assert_eq!(unsafe { read(view_of(owner, FIRST)) }.equipped_index, -1);

            menu.screen(screen, closing);
            let bag = unsafe { read(view_of(owner, FIRST)) };
            assert_eq!(bag.equipped_index, 0, "screen {screen}, closing {closing}");
            assert_eq!(bag.items[0].id, HANDGUN);
        }
    }

    // --- A save made after the game last asked for a bag ---

    /// What the game's `organize` (`0x004DA9D0`) leaves in the six it was
    /// handed: the two-slot items first, each followed by a filler counted 1,
    /// then the single items, and no hole between them. The slot in hand is
    /// the one that item is in now (`0x004DAE8B` on).
    ///
    /// Panics when they do not fit in six, where the game's own assertion
    /// (`0x00401F50`) closes it.
    pub(crate) fn game_organizes(view: *mut Bag) {
        let mut bag = unsafe { read(view) };
        let (mut pairs, mut singles) = (Vec::new(), Vec::new());

        for (slot, item) in (0..).zip(bag.items).filter(|(_, item)| !item.is_empty() && item.id != TAIL) {
            if crate::game::inventory::is_two_slot(item.id) {
                pairs.extend([(slot, item), (-1, Item { id: TAIL, count: 1 })]);
            } else {
                singles.push((slot, item));
            }
        }

        pairs.extend(singles);
        assert!(pairs.len() <= BAG_SIZE, "the game closes here: {:?}", bag.items);
        if bag.equipped_index != -1 {
            let now = pairs.iter().position(|&(slot, _)| slot == bag.equipped_index);
            bag.equipped_index = now.map_or(-1, |slot| slot as i32);
        }
        pairs.resize(BAG_SIZE, (-1, Item::EMPTY));
        bag.items = std::array::from_fn(|slot| pairs[slot].1);
        unsafe { write(view, &bag) };
    }

    /// The game copies its own bag into the save, and a load copies it back.
    fn own_items(owner: usize, offset: usize) -> [Item; BAG_SIZE] {
        unsafe { read((owner + offset) as *const Bag) }.items
    }

    /// The report: "lost my grappling hook on the start when I reloaded the
    /// game". A shot, a reload or a Combine writes into the six after the
    /// game was handed them, and with one character alone nothing may ask for
    /// that bag again before a save made on the spot. The game then saved its
    /// own copy from before, the record described the six from after, and on
    /// load the two did not match: everything outside the window was dropped,
    /// and the box with it.
    #[test]
    fn a_save_right_after_the_game_last_wrote_the_bag_brings_everything_back() {
        let _turn = serial();
        let owner = fresh_owner();

        game_writes(owner, FIRST, &[HANDGUN, 0x10, 0x11, 0x12, 0x13, 0x14]);
        with_view(view_of(owner, FIRST), |window| {
            for (index, id) in (6..12).zip([0x40, 0, HOOKSHOT, TAIL, 0x41, 0]) {
                window.store_mut().set(index, if id == 0 { Item::EMPTY } else { item(id) });
            }
            window.set_position(6);
        });

        // The last question, and what the game does with the answer.
        game_organizes(view_of(owner, FIRST));

        let saved = snapshot();
        let in_the_save = own_items(owner, FIRST);
        let (_, position, items) = &saved[0];
        assert_eq!(items[*position..*position + BAG_SIZE], in_the_save);

        // The load.
        let restores = saved
            .into_iter()
            .map(|(offset, position, items)| Restore { offset, position, items })
            .collect();
        forget_all();
        stage(restores);

        let back = store_ids(owner, FIRST);
        for id in [HANDGUN, 0x10, 0x11, 0x12, 0x13, 0x14, 0x40, HOOKSHOT, 0x41] {
            assert!(back.contains(&id), "{id:#x} did not survive the reload: {back:?}");
        }
    }

    // --- What the game does with the bag as soon as a save is loaded ---

    const RIBBON: i32 = 55;

    /// The game's `find_item` over the six it was handed, and then over the
    /// other pages the way the hook shows them.
    /// The game taking one of something, as it does with a ribbon in both
    /// places a save is paid for: it asks for the bag and whether there is any,
    /// asks for the bag again, and has `0x004DB910` take one. That empties the
    /// slot and tidies the six only when it was the last (`0x004DC3E0`).
    pub(crate) fn game_takes_one(owner: usize, offset: usize, id: i32) -> bool {
        if game_looks_for(view_of(owner, offset), id, Rest::WhereItWas).is_none() {
            return false;
        }

        let view = view_of(owner, offset);
        let slot = game_finds(view, id);
        let mut bag = unsafe { read(view) };
        if bag.items[slot].count > 1 {
            bag.items[slot].count -= 1;
            unsafe { write(view, &bag) };
        } else {
            game_clears(view, slot);
            game_organizes(view);
        }
        true
    }

    fn game_finds(view: *mut Bag, id: i32) -> usize {
        game_looks_for(view, id, Rest::OnTheFind).unwrap_or_else(|| panic!("the game does not find {id}"))
    }

    fn game_looks_for(view: *mut Bag, id: i32, rest: Rest) -> Option<usize> {
        let look = || {
            let six = unsafe { read(view) }.items;
            six.iter().position(|item| item.id == id).map_or(-1, |slot| slot as i32)
        };
        let slot = if look() == -1 { probe_positions(view, rest, look).unwrap_or(-1) } else { look() };
        usize::try_from(slot).ok()
    }

    /// The character who holds a shaft key in its lock is asked for it sixty
    /// times a second (`0x004F33F6`), and so is anybody with the ice pick in
    /// room 12 of the train (`0x00564BCF`). With the key on the second page
    /// the window went there and back every time, and for most of each frame
    /// the game saw nothing in hand.
    #[test]
    fn being_asked_whether_something_is_there_moves_nothing() {
        const KEY: i32 = 0x7F;
        let _turn = serial();
        let owner = fresh_owner();
        game_writes(owner, FIRST, &[HANDGUN, 0x10, 0x11, 0x12, 0x13, 0x14]);
        unsafe {
            let own = (owner + FIRST) as *mut Bag;
            let mut bag = read(own);
            bag.equipped_index = 0;
            write(own, &bag);
        }
        stage(vec![record(FIRST, &[HANDGUN, 0x10, 0x11, 0x12, 0x13, 0x14, 0x40, 0x41, 0, 0, KEY, 0x42])]);
        let view = view_of(owner, FIRST);
        let before = unsafe { read(view) };
        let everything = store_ids(owner, FIRST);

        assert!(game_looks_for(view, KEY, Rest::WhereItWas).is_some());
        assert!(unsafe { read(view) } == before, "the view changed");
        assert!(game_looks_for(view, 0x43, Rest::WhereItWas).is_none());
        assert!(unsafe { read(view) } == before, "the view changed");
        assert_eq!(store_ids(owner, FIRST), everything);

        // The routine that takes it away needs to see it.
        let slot = game_finds(view, KEY);
        assert_eq!(id_at(view, slot), KEY);
    }

    /// A save made with an ink ribbon spends it when it is loaded: the bag is
    /// asked for and searched (`0x0060F1B2`), asked for again, and searched
    /// once more by the routine that takes one away (`0x004DB910`). The weapon
    /// is on the first page here, the hookshot and the ribbon on the second,
    /// and the bag has just been put back from the side file.
    #[test]
    fn the_ribbon_spent_on_load_costs_nothing_else() {
        let _turn = serial();
        let owner = fresh_owner();
        let everything = [HANDGUN, 0x10, 0x11, 0x12, 0x13, 0x14, HOOKSHOT, TAIL, 0x40, 0x41, RIBBON, 0x42];

        game_writes(owner, FIRST, &everything[..6]);
        unsafe {
            let own = (owner + FIRST) as *mut Bag;
            let mut bag = read(own);
            bag.equipped_index = 0;
            write(own, &bag);
        }
        stage(vec![record(FIRST, &everything)]);

        game_finds(view_of(owner, FIRST), RIBBON);

        let view = view_of(owner, FIRST);
        let slot = game_finds(view, RIBBON);
        game_clears(view, slot);
        game_organizes(view);

        let mut left = store_ids(owner, FIRST);
        let mut expected = everything.map(|id| if id == RIBBON { 0 } else { id }).to_vec();
        left.sort_unstable();
        expected.sort_unstable();
        assert_eq!(left, expected);

        // And the weapon is back in hand.
        let bag = unsafe { read(view_of(owner, FIRST)) };
        assert_eq!(bag.items[bag.equipped_index as usize].id, HANDGUN);
    }
}
