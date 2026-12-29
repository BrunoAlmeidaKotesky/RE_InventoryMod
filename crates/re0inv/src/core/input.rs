//! The keys of the mod's own, and what a scroll does.
//!
//! The panel shows six slots and the store holds more. The wanted behaviour is
//! the obvious one: with the selection on the bottom row, pressing down brings
//! the next row into view instead of doing nothing. That press is the game's
//! to take, and it hands it over when it finds no row below (`hook/edge.rs`).
//! What is read here, from a thread of the mod's, is what the game has no use
//! for: Page Up and Page Down, Home, the two stick clicks, and the save key.
//!
//! Only downwards. Pressing up on the top row already moves to the tabs above
//! the panel, and taking that over would break something the player uses. The
//! list wraps instead, so everything is reachable by carrying on down.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::core::gamepad::{
    Controller, Sticks, BUTTON_LEFT_THUMB, BUTTON_RIGHT_THUMB,
};
use crate::core::logging::{log_debug, log_info};
use crate::debug::probe;
use crate::game::inventory::{BAG_SIZE, SLOT_TWO_FILLER};
use crate::hook::panel::{self, Selection};
use crate::store::registry;
use crate::win32::{
    GetAsyncKeyState, GetCurrentProcessId, GetForegroundWindow, GetWindowThreadProcessId,
    KEY_PRESSED,
};

/// Shows the item box in place of the partner's bag.
const VK_HOME: i32 = 0x24;

const VK_PAGE_UP: i32 = 0x21;
const VK_PAGE_DOWN: i32 = 0x22;

const VK_F6: i32 = 0x75;
const VK_F7: i32 = 0x76;
const VK_F8: i32 = 0x77;
const VK_F9: i32 = 0x78;
const VK_F10: i32 = 0x79;
const VK_F11: i32 = 0x7A;
const VK_F12: i32 = 0x7B;

const COMMAND_KEYS: [i32; 10] = [
    VK_HOME,
    VK_PAGE_UP,
    VK_PAGE_DOWN,
    VK_F6,
    VK_F7,
    VK_F8,
    VK_F9,
    VK_F10,
    VK_F11,
    VK_F12,
];

const POLL_INTERVAL: Duration = Duration::from_millis(40);

/// One row of two slots per press.
const SCROLL_STEP: i32 = 1;

pub fn run(ini: PathBuf, debug_keys: bool) {
    #[cfg(any(feature = "expanded", feature = "itembox"))]
    {
        log_info!("Inventory scrolling: press down on the bottom row, or click the right stick.");
        log_info!("Page Up and Page Down also scroll it directly.");
    }
    #[cfg(feature = "itembox")]
    log_info!("Item box: choose it on the typewriter prompt, or press Home in the inventory.");
    if debug_keys {
        log_info!("Debug keys: F6 partner unseen, F7 selection scan, F8 remove hooks, F9 scan, F10 narrow, F11 inspect, F12 memory map.");
    }

    let controller = Controller::load();

    let mut command_was_down = [false; COMMAND_KEYS.len()];
    let mut was_focused = false;
    let mut sticks = Sticks::default();
    let mut save_was_down = false;
    let mut pad_seen = false;

    let mut last_cursor: Option<i32> = None;
    let mut last_phase: Option<i32> = None;
    let mut menu_was_open = false;
    let mut last_fields: Option<panel::Snapshot> = None;

    loop {
        crate::debug::hang::beat();

        // Keys read as released while another window has the focus. One that
        // is still held when the player comes back would look freshly
        // pressed, so the first look after returning only records what is
        // down and acts on nothing.
        let focused = game_has_focus();
        let returning = focused && !was_focused;
        was_focused = focused;

        for (index, &key) in COMMAND_KEYS.iter().enumerate() {
            let down = pressed(key);

            if down && !command_was_down[index] && !returning {
                dispatch_command(key, &ini, debug_keys);
            }
            command_was_down[index] = down;
        }

        let cursor = panel::cursor();
        if cursor != last_cursor {
            last_cursor = cursor;

            // All four candidates together, so a wrong pick is obvious from one
            // session rather than needing another round of guessing.
            if debug_keys {
                log_debug!(
                    "Selection {cursor:?}; candidates {:?} at {:X?}.",
                    panel::cursor_candidates(),
                    panel::CURSOR_CANDIDATES
                );
            }
        }

        if debug_keys {
            crate::debug::selection::sample();
        }

        let phase = panel::phase();
        if phase != last_phase {
            log_debug!(
                "Menu phase {:?} -> {:?}, cursor {:?}",
                last_phase,
                phase,
                cursor
            );
            last_phase = phase;
        }

        // The box belongs to one visit to the inventory screen. Watching the
        // screen close is what ends it.
        let menu_open = panel::is_open();
        if menu_was_open && !menu_open {
            crate::feature::item_box::close_with_menu();
            // The game is about to read the equipped index off the bags; a
            // weapon scrolled out of view would read as holstered.
            registry::keep_equipped_visible_all();
        }
        menu_was_open = menu_open;

        // The fields the mod reasons about, whenever one of them changes.
        // This is how the phases and modes above were pinned down, and how a
        // wrong reading shows up in one run instead of a round of guessing.
        let fields = if menu_open { panel::snapshot() } else { None };
        if fields != last_fields {
            if let Some(fields) = fields {
                log_debug!("Menu {fields:?}");
            }
            last_fields = fields;
        }

        // The list sees to the row it holds in its own step. One that closed
        // without another step still has to let go of it.
        if !menu_open {
            follow_the_choice();
        }

        // Said once, to tell a controller that is connected and silent from one
        // that is not being read.
        let buttons = controller.as_ref().map_or(0, |pad| pad.buttons());
        if buttons != 0 && !pad_seen {
            pad_seen = true;
            log_info!("Controller reporting: buttons 0x{buttons:04X}.");
        }

        // Clicking the right stick scrolls outright, wherever the selection is.
        // Clicking the left stick shows the box, the same as Home does. Both
        // together ask for a save, when saving anywhere is on; a click then
        // waits a moment to see whether it is half of that.
        let save_key = crate::feature::save_anywhere::key();
        let clicks = sticks.look(
            buttons & BUTTON_LEFT_THUMB != 0,
            buttons & BUTTON_RIGHT_THUMB != 0,
            std::time::Instant::now(),
            save_key.is_some(),
        );
        if clicks.right {
            scroll_or_wrap();
        }
        if clicks.left {
            show_box();
        }

        // Which save room the player is in, or was last in, is what a save
        // made anywhere gets labelled with.
        crate::feature::save_anywhere::watch_room();

        // Saving anywhere: its key, or both sticks. Only the wish is recorded
        // here; the game's own thread decides whether it may happen.
        let save = save_key.is_some_and(pressed);
        if (save && !save_was_down && !returning) || clicks.both {
            crate::feature::save_anywhere::request();
        }
        save_was_down = save;

        // Makes a backup that was asked for, once its files are ready.
        #[cfg(any(feature = "expanded", feature = "itembox", feature = "saveanywhere"))]
        crate::save::backup::tick();

        std::thread::sleep(POLL_INTERVAL);
    }
}

/// What a scroll would move right now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    /// The characters' bags, together.
    Bags,
    /// The item box, standing in for the partner's bag.
    Box,
    /// The partner's own bag alone, at this offset: the target of an
    /// exchange, while the played half holds the item being given.
    Partner(usize),
}

/// Where a scroll goes at this moment, if anywhere.
///
/// Only two phases move a live cursor over a window this mod can slide:
/// browsing the played half, and choosing the partner-side slot of an
/// exchange while the box is what the partner's half shows. Everywhere else
/// the game is holding an index it took earlier — the slot confirmed for the
/// action submenu, saved at `+0x2B8` — and sliding the window under it hands
/// Use, Combine and Examine a different item than the one on screen. That is
/// exactly what happened: pressing down to reach "Examine" scrolled the bag
/// underneath, and Examine showed whatever had slid under the saved slot.
///
/// The partner's real bag is left alone even in its own phase: the saved
/// slot belongs to the played half, and the bags only scroll together.
///
/// For a press of down this is asked on the game's own thread, in the middle
/// of the step that took the press. For Page Down and the stick click it is
/// asked on the mod's, and the game could confirm an item between the answer
/// and the scroll: a few instructions, and only for a player pressing both at
/// the same instant.
fn scroll_target() -> Option<Target> {
    match live_selection()? {
        // Choosing the second item of a Combine: allowed once the first
        // item's row is held still, which is what keeps `+0x2B4` true.
        (_, Selection::Second)
            if panel::first_item_is_in_the_bag() && !row_is_held() =>
        {
            None
        }
        (target, _) => Some(target),
    }
}

/// The selection the player's keys move right now, and what it moves over.
fn live_selection() -> Option<(Target, Selection)> {
    match panel::phase()? {
        panel::PHASE_BROWSING => Some((Target::Bags, Selection::Played)),
        panel::PHASE_SECOND_ITEM => Some((Target::Bags, Selection::Second)),
        panel::PHASE_PARTNER_HALF if crate::feature::item_box::is_open() => {
            Some((Target::Box, Selection::OtherHalf))
        }
        // An exchange aimed at the partner: only the partner's bag slides.
        // The played half holds the item being given by its slot number, so
        // it must stay exactly where it is.
        panel::PHASE_PARTNER_HALF => {
            let offset = crate::hook::accessor::partner_offset()?;
            Some((Target::Partner(offset), Selection::OtherHalf))
        }
        _ => None,
    }
}

/// The offset of the bag that has a row held still, while one has.
static HELD_IN: Mutex<Option<usize>> = Mutex::new(None);

fn row_is_held() -> bool {
    HELD_IN.lock().is_ok_and(|held| held.is_some())
}

/// The state of this module's lock, for the hang report.
pub fn lock_states() -> [(&'static str, &'static str); 1] {
    [("held row", crate::debug::hang::describe_lock(&HELD_IN))]
}

/// Everything the list needs set right on either side of the keys.
pub fn settle() {
    follow_the_choice();
    settle_selection();
}

/// Holds the first item's row while the second item of a Combine is being
/// chosen, so that the slot the game saved keeps naming it however far the
/// rest of the bag scrolls, and lets go of it when the choice is over.
///
/// In the list's own step, so in the same frame the choice begins or ends.
/// The mod's thread used to do it, up to a poll later, and a confirm that got
/// in before it opened the commands of one item over the slot of another:
/// "Leave" would have put down something else.
fn follow_the_choice() {
    let choosing = panel::phase() == Some(panel::PHASE_SECOND_ITEM)
        && panel::first_item_is_in_the_bag();
    let Ok(mut held) = HELD_IN.lock() else { return };

    match *held {
        None if choosing => *held = hold_first_item(),
        Some(offset) if !choosing => {
            *held = None;
            release_first_item(offset);
        }
        _ => {}
    }
}

/// Lets the rows follow one another again, with the selection still on the
/// item it was on, wherever that is shown now.
fn release_first_item(offset: usize) {
    let on = panel::cursor();
    let now = registry::unpin(offset, on.and_then(|slot| usize::try_from(slot).ok()));
    log_info!("The held row is released.");

    // Closed in the middle of the choice: no selection to keep, and by now
    // maybe no menu to keep it in.
    if !panel::is_open() {
        return;
    }
    if let (Some(from), Some(to)) = (on, now) {
        // Safety: the list is up.
        unsafe { panel::move_row(Selection::Played, from, to as i32) };
    }
}

/// Holds the first item's row; returns the bag offset it was held in.
fn hold_first_item() -> Option<usize> {
    let offset = crate::hook::accessor::played_offset()?;
    let first = usize::try_from(panel::cursor()?).ok()?;

    if !registry::pin_row(offset, first / 2) {
        return None;
    }

    log_info!(
        "Choosing a second item: row {} stays put while the rest of the bag scrolls.",
        first / 2 + 1
    );
    Some(offset)
}

/// What every scroll ends with: the selection checked against what slid
/// under it, the panel redrawn, the log told.
fn after_scroll() {
    settle_selection();
    panel::request_redraw();
    report();
}

/// Pulls the selection off the tail of a two-slot item, if it is on one.
///
/// Two things put it there: the game's own step down the right column
/// (`0x005E20D6`, `0x005E4CC9`), and a window sliding under a selection that
/// stays. Asked by the hook ahead of the keys, every frame the list is up, so
/// that nothing is ever confirmed on a tail; and after every scroll, so that
/// it does not show there either.
pub fn settle_selection() {
    let Some((target, selection)) = live_selection() else { return };
    let Some(cursor) = selection.slot() else { return };
    let Ok(slot) = usize::try_from(cursor) else { return };

    let under_it = match target {
        Target::Bags => crate::hook::accessor::played_offset()
            .and_then(|offset| registry::item_in_view(offset, slot)),
        Target::Box => crate::feature::item_box::item_in_view(slot),
        Target::Partner(offset) => registry::item_in_view(offset, slot),
    };
    if !under_it.is_some_and(|item| item.id == SLOT_TWO_FILLER) {
        return;
    }

    log_info!("The selection was on the tail of a two-slot item; pulled onto its head.");

    // Safety: the phase says that the screen is up.
    unsafe { panel::pull_left(selection, cursor) };
}

fn scroll_by(target: Target, rows: i32) -> bool {
    match target {
        Target::Bags => registry::scroll_all(rows) > 0,
        Target::Box => crate::feature::item_box::scroll(rows),
        Target::Partner(offset) => registry::scroll_offset(offset, rows),
    }
}

/// Whether what the selection is over has no more rows to show.
///
/// The bags scroll together and can be pages apart, each opening on its
/// weapon. The list is over when the one being gone through is. Waiting for
/// the other to be over too left the player with up to three presses of down
/// that did nothing.
fn at_the_end(target: Target) -> bool {
    match target {
        Target::Bags => crate::hook::accessor::played_offset().is_some_and(registry::at_the_end),
        // These go by themselves, and a scroll that moves nothing says so.
        Target::Box | Target::Partner(_) => false,
    }
}

/// Back to the first slot, for carrying on past the end.
fn rewind(target: Target) -> bool {
    match target {
        Target::Bags => registry::rewind_all() > 0,
        Target::Box => crate::feature::item_box::scroll(i32::MIN / 2),
        Target::Partner(offset) => registry::scroll_offset(offset, i32::MIN / 2),
    }
}

/// Whether `key` is held, as far as this game is concerned.
///
/// `GetAsyncKeyState` answers for the whole desktop, not for a window. Asked
/// on its own it made the mod act on keys typed into any other program while
/// the game sat in the background: Page Down in a browser scrolled the
/// inventory, Home opened the box. A key only counts while the game's own
/// window is the one being typed into.
fn pressed(key: i32) -> bool {
    if !game_has_focus() {
        return false;
    }

    let state = unsafe { GetAsyncKeyState(key) };
    state as u16 & KEY_PRESSED != 0
}

/// Whether the foreground window belongs to this process.
fn game_has_focus() -> bool {
    // Safety: both calls take no pointers this code has to keep valid; the
    // window handle is only handed back to the system, never dereferenced.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return false;
        }

        let mut owner = 0u32;
        GetWindowThreadProcessId(window, &mut owner);
        owner == GetCurrentProcessId()
    }
}

fn dispatch_command(key: i32, ini: &Path, debug_keys: bool) {
    match key {
        VK_HOME => show_box(),
        VK_PAGE_UP => scroll_focused(-SCROLL_STEP),
        VK_PAGE_DOWN => scroll_focused(SCROLL_STEP),

        // Everything below is diagnostic and stays behind the config switch.
        _ if !debug_keys => {}

        #[cfg(any(feature = "expanded", feature = "itembox", feature = "saveanywhere"))]
        VK_F6 => crate::hook::accessor::toggle_partner_unseen(),
        VK_F7 => crate::debug::selection::report(),
        VK_F8 => unsafe {
            crate::hook::remove_all_installed();
            crate::feature::remove_all();
            #[cfg(any(feature = "expanded", feature = "itembox", feature = "saveanywhere"))]
            crate::save::remove_installed();
        },
        VK_F9 => probe::scan(ini),
        VK_F10 => probe::narrow(ini),
        VK_F11 => probe::inspect(),
        VK_F12 => probe::log_regions(),
        _ => {}
    }
}

/// Reports where each window landed, and what the panel has been told.
fn report() {
    if let Some((position, capacity, empty)) = crate::feature::item_box::state() {
        log_info!(
            "Item box: showing slots {}-{} of {}, {} free.",
            position + 1,
            position + BAG_SIZE,
            capacity,
            empty
        );
    }

    for (bag, position, capacity, empty) in registry::positions() {
        log_info!(
            "Bag 0x{:08X}: showing slots {}-{} of {}, {} free.",
            bag,
            position + 1,
            position + BAG_SIZE,
            capacity,
            empty
        );
    }

    log_debug!(
        "Panel drawn {} time(s); cursor now {:?}.",
        panel::draw_count(),
        panel::cursor()
    );
}

/// Scrolls whatever the selection is over by `rows`, if a scroll is allowed.
fn scroll_focused(rows: i32) {
    let Some(target) = scroll_target() else { return };

    if scroll_by(target, rows) {
        after_scroll();
    } else {
        report();
    }
}

/// Scrolls down a row, starting over from the top at the end of the list.
///
/// Shared by the right stick click and by pressing against the bottom row: both
/// mean "show me the next rows", and both need somewhere to go once there are
/// no next rows left.
///
/// The selection stays where it is and the next items arrive under it.
/// Following the old item upward was tried first, and it reads exactly
/// backwards: the player pressed down to reach the new items, not to keep
/// holding the old one.
pub fn scroll_or_wrap() {
    let Some(target) = scroll_target() else { return };

    if !at_the_end(target) && scroll_by(target, SCROLL_STEP) {
        after_scroll();
        return;
    }

    if rewind(target) {
        log_info!("Wrapped back to the first slot.");
        after_scroll();
    }
}

/// Shows the item box in place of the partner's bag, over the item list.
///
/// Opening only. An open box stays until the menu closes, so an accidental
/// stick click cannot make it vanish mid-use.
///
/// And only while the list is up. What is open answers for the partner's bag
/// until the screen closes, and out in the world there is no screen to close:
/// the left stick clicked on the way out of a room with a typewriter left the
/// box answering for the partner wherever the two went, and on show in the
/// next inventory, however far from any typewriter.
///
/// The panel is asked to redraw: the icons are built when the inventory opens,
/// so swapping what the panel is showing is exactly the case that needs one.
fn show_box() {
    if !panel::shows_the_bags() {
        log_debug!("The item box only opens over the inventory.");
        return;
    }

    crate::feature::item_box::open_from_key();
    panel::request_redraw();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::Item;
    use crate::hook::accessor::PLAYED_IN_TESTS;
    use crate::hook::panel::tests::FakeMenu;
    use crate::store::registry::tests::{fresh_owner, game_writes, serial, view_of, FIRST, SECOND};
    use std::sync::atomic::Ordering;

    /// The list up over a bag of twelve things, 1 to 12, with the partner's
    /// next to it holding the same.
    struct List {
        menu: FakeMenu,
        _turn: std::sync::MutexGuard<'static, ()>,
    }

    impl List {
        fn new() -> List {
            let turn = serial();
            let owner = fresh_owner();
            for offset in [FIRST, SECOND] {
                game_writes(owner, offset, &[1, 2, 3, 4, 5, 6]);
                registry::with_view(view_of(owner, offset), |window| {
                    for index in 6..12 {
                        window.store_mut().set(index, Item { id: index as i32 + 1, count: 1 });
                    }
                });
            }
            PLAYED_IN_TESTS.store(FIRST, Ordering::Relaxed);

            let mut menu = FakeMenu::new();
            menu.phase(panel::PHASE_BROWSING);
            List { menu, _turn: turn }
        }

        /// The six in view, as the game sees them.
        fn shown(&self) -> Vec<i32> {
            (0..BAG_SIZE).filter_map(|slot| registry::item_in_view(FIRST, slot)).map(|item| item.id).collect()
        }

        /// Confirms Combine on `slot`, as the game does: the second selection
        /// starts where the first is, and the step comes to its end.
        fn combine(&mut self, slot: i32) {
            self.menu.cursor(slot);
            self.menu.second_cursor(slot);
            self.menu.phase(panel::PHASE_SECOND_ITEM);
            settle();
        }
    }

    impl Drop for List {
        fn drop(&mut self) {
            self.menu.phase(0);
            follow_the_choice();
            PLAYED_IN_TESTS.store(0, Ordering::Relaxed);
        }
    }

    /// Both ends of the choice fall in the step that made them: the next key
    /// finds the rows as they stay.
    #[test]
    fn the_first_item_stays_under_its_slot_while_a_second_is_looked_for() {
        let mut list = List::new();
        list.combine(2);
        assert_eq!(list.shown(), [1, 2, 3, 4, 5, 6]);

        for shown in [[5, 6, 3, 4, 7, 8], [7, 8, 3, 4, 9, 10], [9, 10, 3, 4, 11, 12], [1, 2, 3, 4, 5, 6]] {
            scroll_or_wrap();
            assert_eq!(list.shown(), shown);
        }

        // A change of mind, three rows further down: the commands of the first
        // item are up again, over the slot they were opened on.
        (0..3).for_each(|_| scroll_or_wrap());
        list.menu.phase(6);
        settle();
        assert_eq!(list.shown(), [1, 2, 3, 4, 5, 6]);
        assert_eq!(Selection::Played.slot(), Some(2));
    }

    /// Combined with something on another page: the selection goes there with
    /// the game, and stays on it when the rows are one after another again.
    #[test]
    fn the_selection_stays_on_what_was_combined() {
        let mut list = List::new();
        list.combine(2);
        (0..3).for_each(|_| scroll_or_wrap());
        assert_eq!(list.shown(), [9, 10, 3, 4, 11, 12]);

        list.menu.cursor(1);
        list.menu.phase(panel::PHASE_BROWSING);
        settle();

        assert_eq!(list.shown(), [7, 8, 9, 10, 11, 12]);
        assert_eq!(Selection::Played.slot(), Some(3), "item 10");
    }

    /// The personal item is not in any of the rows, and none is held for it.
    #[test]
    fn a_first_item_outside_the_bag_holds_no_row() {
        let mut list = List::new();
        list.menu.personal(true);
        list.combine(2);

        scroll_or_wrap();
        assert_eq!(list.shown(), [3, 4, 5, 6, 7, 8]);
    }

    /// The list closing in the middle of the choice, with no step after it.
    /// The row is let go of, and nothing is written to the menu.
    #[test]
    fn a_list_that_closes_lets_go_of_the_row() {
        let mut list = List::new();
        list.combine(2);
        (0..3).for_each(|_| scroll_or_wrap());
        assert!(row_is_held());

        list.menu.phase(0);
        list.menu.cursor(1);
        follow_the_choice();
        assert!(!row_is_held());
        assert_eq!(Selection::Played.slot(), Some(1));
    }

    /// Each bag opens on its weapon, so the two can be pages apart. The one
    /// being gone through starts over when it is through, whatever the other
    /// still has to show.
    /// Out in the world the box would go on answering for the partner, with
    /// no screen to put it away.
    #[cfg(feature = "itembox")]
    #[test]
    fn the_box_opens_over_the_list_and_nowhere_else() {
        use crate::feature::item_box;

        const TAKING: i32 = 2;
        const GONE: i32 = 7;
        const BACK_TO_THE_WORLD: i32 = 3;

        let mut list = List::new();
        item_box::enable(12);
        item_box::allow_anywhere(true);

        for (screen, closing, phase) in [
            (0, 0, 0),
            (GONE, BACK_TO_THE_WORLD, panel::PHASE_BROWSING),
            (TAKING, 0, panel::PHASE_BROWSING),
        ] {
            list.menu.screen(screen, closing);
            list.menu.phase(phase);
            show_box();
            assert!(!item_box::is_open(), "screen {screen}, closing {closing}, phase {phase}");
        }

        list.menu.screen(0, 0);
        list.menu.phase(panel::PHASE_BROWSING);
        show_box();
        assert!(item_box::is_open());

        item_box::abandon();
        item_box::allow_anywhere(false);
        item_box::switch_off();
    }

    #[test]
    fn the_list_starts_over_from_its_own_end() {
        let list = List::new();
        registry::scroll_offset(FIRST, 3);
        assert_eq!(list.shown(), [7, 8, 9, 10, 11, 12]);

        scroll_or_wrap();
        assert_eq!(list.shown(), [1, 2, 3, 4, 5, 6]);

        // The other way round the partner's waits at its end.
        registry::scroll_offset(SECOND, 3);
        scroll_or_wrap();
        assert_eq!(list.shown(), [3, 4, 5, 6, 7, 8]);
        assert_eq!(registry::item_in_view(SECOND, 0).map(|item| item.id), Some(7));
    }
}
