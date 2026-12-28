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
use std::sync::atomic::{AtomicBool, Ordering};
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
    // The bag offset whose row is being held, while one is.
    let mut held_row: Option<usize> = None;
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

        // While a second item is being chosen, the first one's row is held
        // still, so the slot the game saved keeps naming it however far the
        // rest of the store scrolls. Released the moment the choice is over.
        let choosing_second = menu_open && panel::phase() == Some(panel::PHASE_SECOND_ITEM);
        if choosing_second && held_row.is_none() {
            held_row = hold_first_item();
        } else if !choosing_second {
            if let Some(offset) = held_row.take() {
                registry::unpin(offset, panel::cursor().and_then(|c| usize::try_from(c).ok()));
                log_info!("The held row is released.");
            }
        }
        ROW_HELD.store(held_row.is_some(), Ordering::Relaxed);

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
            toggle_box();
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
        (_, Selection::Second) if !ROW_HELD.load(Ordering::Relaxed) => None,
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

/// Whether a row of the played bag is currently held still.
static ROW_HELD: AtomicBool = AtomicBool::new(false);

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
        VK_HOME => toggle_box(),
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

    if scroll_by(target, SCROLL_STEP) {
        after_scroll();
        return;
    }

    if rewind(target) {
        log_info!("Wrapped back to the first slot.");
        after_scroll();
    }
}

/// Shows the item box in place of the partner's bag.
///
/// Opening only. An open box stays until the menu closes, so an accidental
/// stick click cannot make it vanish mid-use.
///
/// The panel is asked to redraw: the icons are built when the inventory opens,
/// so swapping what the panel is showing is exactly the case that needs one.
fn toggle_box() {
    crate::feature::item_box::open_from_key();
    panel::request_redraw();
}
