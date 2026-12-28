//! Watching the inventory panel being drawn.
//!
//! The store scrolls and the accessors hand the game the scrolled view, but the
//! panel only shows it after the inventory is closed and opened again. So the
//! panel is built when the menu opens rather than redrawn each frame, and the
//! remaining problem is making it rebuild on demand.
//!
//! This records when the drawing runs and, more usefully, the menu object it
//! runs against. That object is the missing argument: with it, a redraw can be
//! asked for rather than waited on.
//!
//! Nothing here changes behaviour. The original instructions are re-executed
//! and control goes straight back.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::logging::{log_debug, log_info};
use crate::game::inventory::BAG_SIZE;
use crate::store::window::ROWS;

/// Draws logged before going quiet. Enough to tell "once per open" from "once
/// per frame" without filling the file.
const LOG_LIMIT: usize = 16;

static DRAWS: AtomicUsize = AtomicUsize::new(0);

/// The menu object the panel was last drawn against.
///
/// Kept so a redraw can be requested later. Zero until the inventory has been
/// opened at least once.
static MENU: AtomicUsize = AtomicUsize::new(0);

/// Where the trampoline hands control back, filled in at install time.
static CONTINUE: AtomicUsize = AtomicUsize::new(0);

/// Entry point of the drawing function, so it can be called deliberately.
static DRAW: AtomicUsize = AtomicUsize::new(0);

/// When the panel was last reported out of date.
static REQUESTED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Guards against redrawing from inside a redraw. The drawing function asks for
/// the bags, and answering that is where the redraw is triggered from.
static REDRAWING: AtomicBool = AtomicBool::new(false);

pub fn set_continue(address: usize) {
    CONTINUE.store(address, Ordering::Relaxed);
}

pub fn set_draw(address: usize) {
    DRAW.store(address, Ordering::Relaxed);
}

/// How long a redraw request stays worth honouring.
///
/// The request is made from the mod's own thread and honoured from the game's,
/// on the next accessor call. Those calls happen every frame whether or not the
/// inventory is open, so a request left standing would eventually be honoured
/// against a menu the player has already closed. Scrolling and the next frame
/// are milliseconds apart; anything older than this did not get its chance and
/// is not going to.
const REDRAW_DEADLINE: Duration = Duration::from_millis(500);

/// Which slots the panels have on them: for each bag the rows of its store
/// that are in view, and for the box, while it is up, its first slot.
#[derive(Debug, PartialEq, Eq)]
struct InView {
    bags: Vec<(usize, [Option<usize>; ROWS])>,
    the_box: Option<usize>,
}

impl InView {
    fn now() -> InView {
        let the_box = crate::feature::item_box::is_open()
            .then(crate::feature::item_box::state)
            .flatten()
            .map(|(position, _, _)| position);

        InView { bags: crate::store::registry::rows_shown(), the_box }
    }
}

/// What was in view when the pictures were last made.
static PICTURED: Mutex<Option<InView>> = Mutex::new(None);

/// Whether the pictures are of other slots than the ones now in view.
///
/// The name and the text of an item come off the bag on every frame, the
/// pictures only from a draw, and the action goes to what the bag holds. With
/// the two on different pages the player leaves, uses or exchanges an item
/// other than the one the cursor is on. It took a scroll while choosing the
/// second item of a Combine and a change of mind: the window went back to
/// where it was with nobody asking for a redraw. Whoever moves a window may
/// forget to ask again, so this looks instead.
fn pictures_are_old() -> bool {
    let now = InView::now();
    PICTURED.lock().is_ok_and(|pictured| pictured.as_ref().is_some_and(|then| *then != now))
}

/// Says the panel is out of date.
///
/// For what `pictures_are_old` cannot see: other items in the same slots.
pub fn request_redraw() {
    if let Ok(mut requested) = REQUESTED_AT.lock() {
        *requested = Some(Instant::now());
    }
}

/// Takes the pending request, if there is one and it is still fresh.
fn take_request() -> bool {
    let Ok(mut requested) = REQUESTED_AT.lock() else {
        return false;
    };

    match requested.take() {
        Some(at) if at.elapsed() < REDRAW_DEADLINE => true,
        Some(at) => {
            log_info!("Redraw request expired after {} ms.", at.elapsed().as_millis());
            false
        }
        None => false,
    }
}

/// Redraws the panel if it was asked for or a window has moved since the last
/// draw, and if that is safe here.
///
/// Called from the bag accessor, which the game reaches on its own thread while
/// a frame is in progress. Doing it from the mod's input thread instead would
/// mean drawing while the game is halfway through drawing.
///
/// # Safety
/// The menu object must still be alive, and the caller must hold no lock the
/// drawing path will want: it asks for the bags, which comes straight back
/// through this mod.
pub unsafe fn redraw_if_needed() {
    // The drawing function asks for the bags, which lands back here. Whatever
    // came up meanwhile is seen to by the first look after it.
    if REDRAWING.load(Ordering::Relaxed) {
        return;
    }

    // Only while the screen is up and interactive. Its object may be freed
    // once it is gone, and while it opens its widgets may not exist yet: a
    // redraw then is the same null write either way. Checked before the
    // request is taken so it stays pending.
    if !screen_holds_the_window() {
        return;
    }

    let Some(menu) = menu() else { return };

    // Examine, Files and the others have the screen to themselves; the list
    // is put right once it is back.
    let list_on_screen = || Fields::of(menu).is_some_and(|fields| fields.screen == SCREEN_LIST);
    let asked = take_request();
    let moved = !asked && list_on_screen() && pictures_are_old();
    if !asked && !moved {
        return;
    }

    let draw = DRAW.load(Ordering::Relaxed);
    if draw == 0 {
        log_info!("Redraw wanted, but the drawing address is unknown.");
        return;
    }

    if moved {
        log_info!("The panel had other slots on it than the bag; drawing it again.");
    } else {
        log_info!("Redrawing panel 0x{menu:08X} through 0x{draw:08X}.");
    }

    // Cleared by the guard even if the call below unwinds, which a plain store
    // after it would not do. A stuck flag would silently disable every redraw
    // from then on.
    REDRAWING.store(true, Ordering::Relaxed);
    let _guard = RedrawGuard;

    crate::game::call::thiscall0(draw, menu);
}

/// Cursor position within the panel, 0 to 5. Two columns, so a row is two.
///
/// Found by differential scan, not by guesswork: `0x2BC` was tried first and
/// read zero for an entire session of navigating the panel. This one was the
/// first field in the object to move repeatedly between values in the range a
/// six-slot selection can hold, and it moved from the first menu open onwards.
///
/// The neighbours at `0x2AC`, `0x2B0` and `0x2BC` behave similarly and are
/// logged alongside it under the probe switch, so a wrong pick here shows up in
/// one run rather than in another round of guessing.
const OFFSET_CURSOR: usize = 0x2B4;

/// The fields that looked like a selection, for telling them apart.
pub const CURSOR_CANDIDATES: [usize; 4] = [0x2AC, 0x2B0, 0x2B4, 0x2BC];
/// Counter the menu bumps as it moves between states.
const OFFSET_PHASE: usize = 0x294;

/// The partner half's own selection, `menu+0x2BC`.
///
/// Proved by the navigation code at `0x005E3BD1`-`0x005E3D6F`, which reads and
/// writes exactly this field while the selection is over there. The played
/// half's cursor above freezes at its last value for that whole time.
const OFFSET_PARTNER_CURSOR: usize = 0x2BC;

/// The menu phase while the selection is in the partner's half.
pub const PHASE_PARTNER_HALF: i32 = 7;

/// The menu phase while the selection moves freely over the played half.
///
/// From the phase dispatch table at `0x5E5794`: phase 2 runs `0x005E1F01`,
/// whose movement code (`0x005E1FE5`-`0x005E2313`) is what steps `+0x2B4`.
/// Confirming an item (`0x005E3825`) copies that cursor to `+0x2B8` and enters
/// the action submenu, phase 0xB; Use, Combine and Examine work from the
/// saved copy, and the description switch at `0x5E582C` reads the live cursor
/// in phase 2 only. So this is the one phase in which the played half's
/// window may slide without pulling a different item under a slot the game
/// has already chosen.
pub const PHASE_BROWSING: i32 = 2;

/// The second cursor, `menu+0x2B8`.
///
/// Confirming an item copies the cursor here (`0x005E382B`) and opens the
/// action submenu (phases 5 then 6). Choosing Combine enters phase 11, and
/// there this is the cursor that moves while `+0x2B4` stays on the first
/// item. Watched in a live session: in phase 11 this field stepped 2, 4, 2,
/// 4 and 3, 0, 3, 5, 4, 2 while `+0x2B4` did not change. Its column flag is
/// `+0x2C5`, seeded from `+0x2C4` at the same moment.
const OFFSET_SECOND_CURSOR: usize = 0x2B8;

/// The menu phase while the second item of a Combine is being chosen.
pub const PHASE_SECOND_ITEM: i32 = 11;

/// Which of the menu's screens is running, `menu+0x290`, dispatched through
/// the table at `0x5DCD90` (`0x005DCB60`): 0 the item list, whose own state is
/// the phase above; 1 Examine; 2 taking an item; 4 Files; 6 waits for the fade
/// before closing. An action writes it for the next frame, which is why it was
/// taken for a one-frame transition once.
const OFFSET_SCREEN: usize = 0x290;

/// The item list, the only one that the phase belongs to.
const SCREEN_LIST: i32 = 0;

/// "Take the Green Herb?" and its answers, run by `0x005E1020`.
const SCREEN_TAKING: i32 = 2;

/// Waiting for the fade, and gone: what `+0x290` holds from the moment the
/// player leaves until the next visit has been drawn once (`0x005DCD78`,
/// `0x005E668E`).
const SCREEN_FADING: i32 = 6;
const SCREEN_GONE: i32 = 7;

/// The two modes that open the screen to take an item instead of to show the
/// list (`0x005E7E70`, `0x005E7E75`); see `mode_of_screen`.
const MODE_TAKING_FIRST: i32 = 1;
const MODE_TAKING_LAST: i32 = 2;

/// Why the screen is closing, `menu+0x2AC`, or zero. The map (1) and the
/// options (2) give way to the list again, which finds everything as it was
/// (`0x005DC140`); 3 is back to the world (`0x005D84CF`).
const OFFSET_CLOSING: usize = 0x2AC;
const CLOSING_FOR_THE_MAP: i32 = 1;
const CLOSING_FOR_THE_OPTIONS: i32 = 2;

/// Bit 0 of `menu+0x148`: the screen is on show. The opening sets it
/// (`0x005E7E19`), the last step of closing clears it (`0x005D8D43`), and none
/// of the screens above runs without it (`0x005DCC09`).
const OFFSET_SHOWN: usize = 0x148;

/// `[inventory manager]+0x2C`: how far the visit has come, dispatched through
/// the table at `0x5D8EFC`. On this step `0x005E7DF0` runs, which opens the
/// screen, or shows it again after the map or the options.
const OFFSET_STEP: usize = 0x2C;
const STEP_SHOWING: i32 = 4;

/// Set with the cursor when the game pulls it left onto the head of a
/// two-slot item (`0x005E206C`): the column the player actually wanted, which
/// the next vertical move restores.
const OFFSET_COLUMN_PREFERENCE: usize = 0x2C4;

/// The first item is the personal one, and not the one at `+0x2B4`.
const OFFSET_PERSONAL_CHOSEN: usize = 0x2C8;

/// The menu object, if the inventory has been drawn at least once.
pub fn menu() -> Option<usize> {
    match MENU.load(Ordering::Relaxed) {
        0 => None,
        address => Some(address),
    }
}

/// Whether the first item of a Combine is the one `+0x2B4` names.
///
/// It is not when that is the personal item, nor when it is something still
/// being taken: "Use" on the question opens the same list, and the thing in
/// hand is kept apart from the bag, at `+0x390` (`0x005DC4A2`-`0x005DC4E9`).
pub fn first_item_is_in_the_bag() -> bool {
    let personal = menu()
        .and_then(|menu| crate::debug::memory::read_array::<1>(menu + OFFSET_PERSONAL_CHOSEN))
        .map(|b| b[0]);
    names_a_slot(personal, mode_of_screen())
}

/// What cannot be read counts as the common case, where a row is held for it.
fn names_a_slot(personal: Option<u8>, mode: Option<i32>) -> bool {
    personal != Some(1) && !is_for_taking(mode)
}

/// Whether the screen was opened to take something, by its mode.
fn is_for_taking(mode: Option<i32>) -> bool {
    matches!(mode, Some(MODE_TAKING_FIRST..=MODE_TAKING_LAST))
}

/// Whether the item list is up to go through the bags. "Use" on "Take the
/// Green Herb?" opens the same list for that one thing, and does not count.
pub fn shows_the_bags() -> bool {
    is_open() && !is_for_taking(mode_of_screen())
}

/// Where the selection is, as the game sees it.
///
/// Read straight out of the menu object rather than by intercepting the code
/// that moves it. Several attempts at finding that code hooked instructions the
/// game never reaches; the field itself is not in any doubt.
pub fn cursor() -> Option<i32> {
    let menu = menu()?;
    crate::debug::memory::read_i32(menu + OFFSET_CURSOR)
}

/// Where the selection is inside the partner's half, while it is over there.
pub fn partner_cursor() -> Option<i32> {
    let menu = menu()?;
    crate::debug::memory::read_i32(menu + OFFSET_PARTNER_CURSOR)
}

// --- Making the partner half usable as the box ---

/// Set while the partner's half of the screen is on show.
///
/// Without it the game draws the player's inventory alone, which is what it
/// does whenever the two characters are apart — and standing at a typewriter,
/// they usually are.
const OFFSET_PARTNER_SHOWN: usize = 0x2CA;

/// Whether items may be moved between the two halves. Zero allows it.
///
/// The game sets this from how close the partner is. The box is not a partner
/// and is never far away, so while it is showing this is forced open and the
/// old value put back afterwards.
const OFFSET_EXCHANGE: usize = 0x28B;

const EXCHANGE_ALLOWED: u8 = 0;

/// What the game had in the exchange field before the box took it over.
static SAVED_EXCHANGE: Mutex<Option<u8>> = Mutex::new(None);

/// Says once what the fields held before the box changed them.
static FORCED: AtomicBool = AtomicBool::new(false);

/// Marks the partner half as being on screen.
///
/// # Safety
/// `menu` must be a live menu object.
pub unsafe fn mark_partner_shown(menu: usize) {
    let shown = (menu + OFFSET_PARTNER_SHOWN) as *mut u8;
    if shown.read_volatile() == 0 {
        shown.write_volatile(1);
    }
}

/// Forces exchanging open, remembering what the game had there.
///
/// # Safety
/// `menu` must be a live menu object.
pub unsafe fn allow_exchange(menu: usize) {
    let exchange = (menu + OFFSET_EXCHANGE) as *mut u8;
    let current = exchange.read_volatile();

    if current == EXCHANGE_ALLOWED {
        return;
    }

    if let Ok(mut saved) = SAVED_EXCHANGE.lock() {
        // Only the first value seen is the game own. Anything later is
        // whatever it recomputed while the box was already showing.
        saved.get_or_insert(current);
    }

    exchange.write_volatile(EXCHANGE_ALLOWED);
}

/// Puts the exchange field back, for a menu we still have in hand.
///
/// # Safety
/// `menu` must be a live menu object.
#[cfg(feature = "itembox")]
pub unsafe fn restore_exchange(menu: usize) {
    let Ok(saved) = SAVED_EXCHANGE.lock() else {
        return;
    };

    if let Some(original) = *saved {
        ((menu + OFFSET_EXCHANGE) as *mut u8).write_volatile(original);
    }
}

/// Puts the menu into the state the box needs, remembering what it replaced.
///
/// Called on every draw as well as from the screen own setup. The game writes
/// both fields itself, so a single write at the start would be undone by its
/// own bookkeeping.
///
/// # Safety
/// `menu` must be the object the panel was drawn against, which is alive for as
/// long as the screen is.
unsafe fn show_partner_half(menu: usize) {
    if !FORCED.swap(true, Ordering::Relaxed) {
        log_info!(
            "Box showing: partner half {}, exchange {}.",
            ((menu + OFFSET_PARTNER_SHOWN) as *const u8).read_volatile(),
            ((menu + OFFSET_EXCHANGE) as *const u8).read_volatile()
        );
    }

    mark_partner_shown(menu);
    allow_exchange(menu);
    hide_partner_marks(menu);
}

// --- Making the box not look like the partner ---

/// The partner's portrait and condition monitor, as widgets of the screen.
///
/// The screen's setup (`0x005E59EA` onwards) asks its layout for instances by
/// number and keeps the pointers: instance 4 at `+0x40C` and 2 at `+0x414`,
/// which the layout names `iS_face_L` and `iS_condition_L`. `0x005E7C30`
/// drives those two from the partner character and the other pair, `+0x408`
/// and `+0x410`, from the one being played.
///
/// With the box in the partner's half they said, wrongly, whose items those
/// were: more than one player, and the author, took the box for the partner.
const PARTNER_MARKS: [usize; 2] = [0x40C, 0x414];

/// Bit 0 of this word in a widget is "drawn" (`0x00880D30` sets and clears it).
const WIDGET_FLAGS: usize = 0x54;

/// `void __thiscall(widget, bool)`: shows or hides one widget.
static SET_VISIBLE: AtomicUsize = AtomicUsize::new(0);

/// One bit per entry of `PARTNER_MARKS` this module hid and has to show again.
static MARKS_HIDDEN: AtomicUsize = AtomicUsize::new(0);
/// The menu object those were hidden on. A screen rebuilt since has its own
/// widgets, as the game made them, and nothing of ours to undo.
static MARKS_MENU: AtomicUsize = AtomicUsize::new(0);

/// Where a widget's vtable can be: inside the game's image. A pointer left in
/// the field by something else does not pass, and is not called through.
const IMAGE: std::ops::Range<usize> = 0x0040_0000..0x0100_0000;

pub fn set_widget_visibility(address: usize) {
    SET_VISIBLE.store(address, Ordering::Relaxed);
}

/// The widget kept at `offset` of the menu, if it reads as an object.
fn widget_at(menu: usize, offset: usize) -> Option<usize> {
    let widget = crate::debug::memory::read_i32(menu + offset)? as u32 as usize;
    if widget == 0 || !widget.is_multiple_of(4) {
        return None;
    }

    let vtable = crate::debug::memory::read_i32(widget)? as u32 as usize;
    IMAGE.contains(&vtable).then_some(widget)
}

/// Hides the partner's portrait and condition while the box is in their half.
///
/// # Safety
/// `menu` must be the live menu object, and this the game's own thread: the
/// game's routine is called to do the hiding.
unsafe fn hide_partner_marks(menu: usize) {
    let set_visible = SET_VISIBLE.load(Ordering::Relaxed);
    if set_visible == 0 {
        return;
    }

    for (bit, offset) in PARTNER_MARKS.iter().enumerate() {
        let Some(widget) = widget_at(menu, *offset) else { continue };
        let Some(flags) = crate::debug::memory::read_i32(widget + WIDGET_FLAGS) else { continue };

        if flags & 1 == 0 {
            continue;
        }

        crate::game::call::thiscall1(set_visible, widget, 0);
        MARKS_MENU.store(menu, Ordering::Relaxed);
        if MARKS_HIDDEN.fetch_or(1 << bit, Ordering::Relaxed) == 0 {
            log_debug!("Box: partner portrait and condition hidden.");
        }
    }
}

// --- Text of our own: what this half is, and where each window sits ---

/// One line of text and where it goes, in the screen's 1280 by 720.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    x: f32,
    y: f32,
    size: u32,
    colour: u32,
}

/// The three lines this module writes on the inventory screen.
const TITLE: usize = 0;
const BOX_PAGE: usize = 1;
const BAG_PAGE: usize = 2;

const LINE_NAMES: [&str; 3] = ["title", "boxpage", "bagpage"];

/// The green of the condition monitors, as the text nodes take a colour:
/// alpha, blue, green, red from the top byte down (`0xFF0000FF` drew red).
const MONITOR_GREEN: u32 = 0xFF8C_BE5A;

/// Where they go, settled by eye on 2026-12-15. The first two sit in the
/// monitor that shows the partner's condition, which is empty while the box
/// has that half; the third in the corner of the middle of the screen, beside
/// the played character's panel.
const DEFAULT_SPOTS: [Spot; 3] = [
    Spot { x: 436.0, y: 104.0, size: 30, colour: 0xFFFF_FFFF },
    Spot { x: 458.0, y: 146.0, size: 24, colour: MONITOR_GREEN },
    Spot { x: 712.0, y: 500.0, size: 20, colour: MONITOR_GREEN },
];

/// Set by the debugging probe: `re0inv_label.txt` beside the game then moves
/// the lines while the game runs, which is how the spots above were found.
static LAYOUT_FILE: AtomicBool = AtomicBool::new(false);

pub fn allow_layout_file(allowed: bool) {
    LAYOUT_FILE.store(allowed, Ordering::Relaxed);
}

struct Lines {
    /// The menu object the nodes were added to. A rebuilt screen freed them.
    menu: usize,
    nodes: [usize; 3],
    /// Set when adding them failed, so it is not tried on every frame.
    failed: bool,
    said: [String; 3],
    spots: [Spot; 3],
    file_seen: Option<std::time::SystemTime>,
}

static LINES: Mutex<Lines> = Mutex::new(Lines {
    menu: 0,
    nodes: [0; 3],
    failed: false,
    said: [String::new(), String::new(), String::new()],
    spots: DEFAULT_SPOTS,
    file_seen: None,
});

/// "7-12 / 24": the slots a window shows, out of how many there are.
fn page_text(position: usize, capacity: usize) -> String {
    let last = (position + BAG_SIZE).min(capacity);
    format!("{}-{} / {}", position + 1, last, capacity)
}

/// Whether the middle of the screen is the item list's, where the counter of
/// the played bag goes. The screens between it and the ones that only wait for
/// a fade put something of their own there: Examine and taking an item a
/// picture, Files a page of names.
///
/// The draw that opens the screen comes first and the field that names it
/// after: `0x005E7DF0` draws at `0x005E7E33` and writes `+0x290` at
/// `0x005E7EA8` or `0x005E7EEC`, by what the screen was opened for. Until then
/// the field holds what the last visit left, 7, or 0 before there was one, and
/// going by it put the counter across the picture of every item picked up.
/// What the screen was opened for is known from the start.
fn list_has_the_middle(phase: Option<i32>, screen: Option<i32>, mode: Option<i32>) -> bool {
    if phase == Some(PHASE_CLOSED) {
        return !matches!(mode, Some(MODE_TAKING_FIRST..=MODE_TAKING_LAST));
    }
    !matches!(screen, Some(1..=5))
}

/// What each line should say right now; empty for a line that is not shown.
fn wanted_lines(menu: usize) -> [String; 3] {
    let mut lines = [String::new(), String::new(), String::new()];

    if crate::feature::item_box::is_open() {
        lines[TITLE] = "ITEM BOX".to_string();
        if let Some((position, capacity, _)) = crate::feature::item_box::state() {
            lines[BOX_PAGE] = page_text(position, capacity);
        }
    }

    let screen = crate::debug::memory::read_i32(menu + OFFSET_SCREEN);
    if !list_has_the_middle(phase(), screen, mode_of_screen()) {
        return lines;
    }

    // Only when there is something to scroll: with six slots the line would
    // say what the panel already shows.
    if let Some(address) = crate::hook::accessor::played_bag_address() {
        let played = crate::store::registry::positions()
            .into_iter()
            .find(|(bag, _, _, _)| *bag == address);
        if let Some((_, position, capacity, _)) = played {
            if capacity > BAG_SIZE {
                lines[BAG_PAGE] = page_text(position, capacity);
            }
        }
    }

    lines
}

/// Brings the three lines up to date: makes them on a screen that has none,
/// changes what they say, shows and hides them.
///
/// # Safety
/// `menu` must be the live menu object, and this the game's thread.
unsafe fn update_lines(menu: usize) {
    let Ok(mut lines) = LINES.lock() else { return };

    if lines.menu != menu {
        lines.menu = menu;
        lines.nodes = [0; 3];
        lines.failed = false;
        lines.said = [String::new(), String::new(), String::new()];
    }

    if lines.failed {
        return;
    }

    reload_spots(&mut lines);

    if lines.nodes[TITLE] == 0 {
        // Under whatever holds the portraits: a node of the screen that is
        // always drawn, at the origin.
        let parent = widget_at(menu, PARTNER_MARKS[0]).and_then(crate::hook::label::parent_of);
        let Some(parent) = parent else { return };

        for line in 0..3 {
            let spot = lines.spots[line];
            match crate::hook::label::add_text(parent, " ", spot.x, spot.y, spot.size, spot.colour) {
                Some(node) => {
                    crate::hook::label::show(node, false);
                    lines.nodes[line] = node;
                }
                None => {
                    lines.failed = true;
                    return;
                }
            }
        }
    }

    say(&mut lines, wanted_lines(menu));
}

/// Writes the lines that changed and turns each one on or off.
///
/// On or off is seen to every time, not only when the words change. As the
/// screen opens the game takes the active bit from everything in it and gives
/// it back to its own widgets alone, so a line that read the same as on the
/// last visit stayed dark until something scrolled: the counter, and the
/// box's title.
///
/// # Safety
/// As `update_lines`.
unsafe fn say(lines: &mut Lines, wanted: [String; 3]) {
    for (line, text) in wanted.into_iter().enumerate() {
        let node = lines.nodes[line];
        if !crate::hook::label::is_node(node) {
            continue;
        }

        let shown = !text.is_empty();
        if text != lines.said[line] {
            if shown {
                crate::hook::label::set_text(node, &text);
            }
            lines.said[line] = text;
        }
        crate::hook::label::show(node, shown);
    }
}

/// Which calls of `tick_lines` look at the screen: one in eight, and the first
/// one with another screen up. The list asks for a bag on every frame, but the
/// question about an item being taken does so once and is then up for as long
/// as the player thinks, with the counter of the list left over its picture.
struct Looks {
    calls: AtomicUsize,
    screen: AtomicI32,
}

impl Looks {
    const fn new() -> Looks {
        Looks { calls: AtomicUsize::new(0), screen: AtomicI32::new(SCREEN_GONE) }
    }

    fn due(&self, screen: i32) -> bool {
        let another = self.screen.swap(screen, Ordering::Relaxed) != screen;
        self.calls.fetch_add(1, Ordering::Relaxed).is_multiple_of(8) || another
    }
}

/// Keeps the lines current between draws. Called every time the inventory
/// asks for a bag.
///
/// # Safety
/// On the game's thread.
pub unsafe fn tick_lines() {
    static LOOKS: Looks = Looks::new();

    let screen = menu().and_then(|menu| crate::debug::memory::read_i32(menu + OFFSET_SCREEN));
    if !LOOKS.due(screen.unwrap_or(SCREEN_GONE)) {
        return;
    }

    let _ = std::panic::catch_unwind(|| {
        let Some(menu) = live_menu() else { return };

        #[cfg(feature = "itembox")]
        if let Some(phase) = phase() {
            crate::feature::box_nav::observe_phase(phase);
        }

        if !has_lines_to_keep(menu) {
            return;
        }
        // Safety: the menu still reads as live, on the game's thread.
        unsafe { update_lines(menu) };
    });
}

/// While the look is being settled: `re0inv_label.txt` beside the game, one
/// line per text as `name x y size colour`, read again whenever it changes.
fn reload_spots(lines: &mut Lines) {
    if !LAYOUT_FILE.load(Ordering::Relaxed) {
        return;
    }

    let Some(path) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("re0inv_label.txt"))) else {
        return;
    };
    let Ok(modified) = std::fs::metadata(&path).and_then(|meta| meta.modified()) else {
        return;
    };
    if lines.file_seen == Some(modified) {
        return;
    }
    lines.file_seen = Some(modified);

    let Ok(text) = std::fs::read_to_string(&path) else { return };

    for row in text.lines() {
        let parts: Vec<&str> = row.split_whitespace().collect();
        let [name, x, y, size, colour] = parts[..] else { continue };
        let Some(line) = LINE_NAMES.iter().position(|known| *known == name) else { continue };
        let (Ok(x), Ok(y), Ok(size), Ok(colour)) = (x.parse(), y.parse(), size.parse(), u32::from_str_radix(colour, 16)) else {
            continue;
        };

        let spot = Spot { x, y, size, colour };
        lines.spots[line] = spot;

        let node = lines.nodes[line];
        if crate::hook::label::is_node(node) {
            // Safety: a node of the live screen, on the game's thread.
            unsafe { crate::hook::label::place(node, x, y, size, colour) };
            log_info!("Line {name} moved: {}", crate::hook::label::describe(node));
        }
    }
}

/// Shows again whatever `hide_partner_marks` hid, once the box is gone.
///
/// # Safety
/// As `hide_partner_marks`.
unsafe fn show_partner_marks(menu: usize) {
    let hidden = MARKS_HIDDEN.swap(0, Ordering::Relaxed);
    let set_visible = SET_VISIBLE.load(Ordering::Relaxed);
    if hidden == 0 || set_visible == 0 {
        return;
    }

    // Only on the screen they were hidden on.
    if MARKS_MENU.swap(0, Ordering::Relaxed) != menu {
        return;
    }

    for (bit, offset) in PARTNER_MARKS.iter().enumerate() {
        if hidden & (1 << bit) == 0 {
            continue;
        }
        if let Some(widget) = widget_at(menu, *offset) {
            crate::game::call::thiscall1(set_visible, widget, 1);
        }
    }
    log_debug!("Box gone: partner portrait and condition shown again.");
}

/// Puts the exchange field back to whatever the game had in it.
///
/// # Safety
/// The menu object must still be alive, which is why this runs while the screen
/// is closing rather than after.
#[cfg(feature = "itembox")]
pub unsafe fn restore_partner_half() {
    let Ok(mut saved) = SAVED_EXCHANGE.lock() else {
        return;
    };

    FORCED.store(false, Ordering::Relaxed);

    let Some(original) = saved.take() else {
        return;
    };

    // Through `phase`, not `menu`: this may run from the input thread after
    // the screen closed, and the object must still read as a live menu
    // before anything is written into it.
    let Some(menu) = live_menu() else { return };

    ((menu + OFFSET_EXCHANGE) as *mut u8).write_volatile(original);
    log_debug!("Exchange state put back to {original}.");
}

/// Highest phase the state machine dispatches (`cmp eax, 0xB` at `0x005E1E94`).
const PHASE_LAST: i32 = 0xB;

/// The menu object, only if it still reads as a live menu right now.
///
/// For writers on the input thread: the pointer alone is not enough, since
/// the object can be freed between one poll and the next.
fn live_menu() -> Option<usize> {
    phase()?;
    menu()
}

/// Drops the remembered menu object.
///
/// The object is freed and rebuilt when the game reloads — dying and loading
/// from the title screen is the everyday case — and the draw hook only
/// records it again once the new one is drawn. In between, the old address
/// reads as whatever the allocator put there: once it read a phase of
/// 782761984, `is_open` said yes, and the next redraw request drew a menu
/// that no longer existed.
pub fn forget_menu() {
    LIST_WAS_UP.store(false, Ordering::Relaxed);
    // A rebuilt screen starts with its own widgets, all as the game made them.
    MARKS_HIDDEN.store(0, Ordering::Relaxed);
    if let Ok(mut lines) = LINES.lock() {
        lines.menu = 0;
        lines.nodes = [0; 3];
    }

    if MENU.swap(0, Ordering::Relaxed) != 0 {
        log_debug!("Menu object forgotten; the next draw records the new one.");
    }
}

/// The fields that say what the screen is doing.
#[derive(Clone, Copy, Debug, Default)]
struct Fields {
    shown: bool,
    screen: i32,
    phase: i32,
    closing: i32,
}

impl Fields {
    /// The last three in a single read. The game writes them a pair at a time
    /// on its own thread, and half of a pair means something else.
    fn of(menu: usize) -> Option<Fields> {
        const LENGTH: usize = OFFSET_CLOSING + 4 - OFFSET_SCREEN;
        let block = crate::debug::memory::read_array::<LENGTH>(menu + OFFSET_SCREEN)?;
        let field = |offset: usize| {
            let at = offset - OFFSET_SCREEN;
            i32::from_le_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]])
        };

        Some(Fields {
            shown: crate::debug::memory::read_i32(menu + OFFSET_SHOWN)? & 1 != 0,
            screen: field(OFFSET_SCREEN),
            phase: field(OFFSET_PHASE),
            closing: field(OFFSET_CLOSING),
        })
    }
}

/// Whether the list was up the last time `phase` looked.
static LIST_WAS_UP: AtomicBool = AtomicBool::new(false);

/// Whether the item list is there for its phase to speak of: on screen, or
/// waiting for a screen of its own, the map or the options to be done with.
///
/// The step that shows the screen needs its past. It is taken with the fields
/// of the last visit still in place, and after the map was opened straight
/// from the room those read exactly as the list's do on its way back from the
/// map: shown, screen 0, not closing, some phase.
fn list_is_up(fields: Fields, step: Option<i32>, was_up: bool) -> bool {
    if !fields.shown {
        return false;
    }
    if step == Some(STEP_SHOWING) {
        return was_up;
    }

    match fields.screen {
        SCREEN_TAKING => false,
        SCREEN_FADING | SCREEN_GONE => {
            matches!(fields.closing, CLOSING_FOR_THE_MAP | CLOSING_FOR_THE_OPTIONS)
        }
        _ => true,
    }
}

/// Whether the lines on the screen may still have to change: with the list up,
/// and while an item is being taken. "Use" shows the list over the item and
/// puts it away again, and the counter has to go with it.
fn has_lines_to_keep(menu: usize) -> bool {
    let taking = |fields: Fields| fields.shown && fields.screen == SCREEN_TAKING;
    is_open() || Fields::of(menu).is_some_and(taking)
}

/// The item list's state counter, for telling an open inventory from a closed
/// one. Closed whenever there is no list, whatever the counter says.
///
/// Only "Exit" puts the counter back to zero (`0x005E364E`). It is left where
/// it was by an item put down where it belongs (`0x005E2829`), the personal
/// item used on something (`0x005DCFCC`) and an item taken after a look at
/// "Use" (`0x005E178F`). Through v1.5.0 the mod went by the counter alone, and
/// after any of those took the inventory for open while the player walked. The
/// window stayed on the page it had been scrolled to; the game, which asks for
/// the weapon in hand as it closes (`0x005D7FA0`), was told that there was
/// none, and put it away.
///
/// A value the state machine could never hold means the object is gone, and
/// the pointer is dropped on the spot rather than trusted once more.
pub fn phase() -> Option<i32> {
    let menu = menu()?;
    let read = |offset: usize| crate::debug::memory::read_i32(menu + offset);

    let fields = Fields::of(menu)?;
    let phase = fields.phase;

    // Three fields the state machine keeps in narrow ranges. Freed memory
    // reused by something else rarely satisfies all of them at once.
    //
    // The cursors get one step of slack past either end. A press on the first
    // or last slot writes the step before wrapping it (`dec` at 0x005E2185,
    // `add 2` at 0x005E22BF, `inc` at 0x005E22E9), and this is also asked from
    // the mod's own thread, which can read the field in between. Taking that
    // for a dead menu dropped a live one: the box closed under the player.
    let slots = -1..=BAG_SIZE as i32 + 1;
    let live = (0..=PHASE_LAST).contains(&phase)
        && read(OFFSET_CURSOR).is_some_and(|cursor| slots.contains(&cursor))
        && read(OFFSET_PARTNER_CURSOR).is_some_and(|cursor| slots.contains(&cursor));

    if !live {
        log_info!("Menu at 0x{menu:08X} reads phase {phase}; it is gone, forgetting it.");
        MENU.store(0, Ordering::Relaxed);
        LIST_WAS_UP.store(false, Ordering::Relaxed);
        return None;
    }

    let up = phase != PHASE_CLOSED && list_is_up(fields, step_of_visit(), LIST_WAS_UP.load(Ordering::Relaxed));
    LIST_WAS_UP.store(up, Ordering::Relaxed);
    Some(if up { phase } else { PHASE_CLOSED })
}

/// All four selection candidates at once, for identifying which is which.
pub fn cursor_candidates() -> Option<[Option<i32>; 4]> {
    let menu = menu()?;
    Some(CURSOR_CANDIDATES.map(|at| crate::debug::memory::read_i32(menu + at)))
}

/// The phase the menu rests at while the inventory is not on screen.
const PHASE_CLOSED: i32 = 0;

/// Whether the item list is up.
///
/// It opens `0 -> 1 -> 2`, stays at two or above for as long as it is there,
/// and `phase` answers zero from the moment it is not. That is a far better
/// answer than the one this replaced: the selection had not moved for a while,
/// which at a typewriter is always true.
pub fn is_open() -> bool {
    phase().is_some_and(|phase| phase != PHASE_CLOSED)
}

/// Whether the item list is up and keeps slot numbers between one frame and
/// the next. While it does, the window belongs to the screen: moving it puts
/// another item under a slot the game has already chosen.
///
/// Every phase of the list counts, from the dispatch table at `0x5E5794`:
/// 2 browsing, 3 the tabs, 4 a move between the two, 5 and 6 the action
/// submenu, 7 the partner half, 8 the ammunition split, 9 "leave this item
/// here?", 10 the item being put down, 11 the second item of a Combine. Only
/// 0 and 1, closed and opening, are the world about to read the bag, and
/// unknown phases count as the world.
///
/// Phase 9 was taken for the screen closing from v0.1.2 to v1.5.0. It is the
/// question the game asks before leaving an item on the floor (`0x005E4953`):
/// the window went back to the equipped weapon while the question was up, and
/// phase 10 then put down whatever sat at the chosen slot of the weapon's
/// page. Hookshots and handguns were lost that way.
pub fn screen_holds_the_window() -> bool {
    matches!(phase(), Some(PHASE_BROWSING..=PHASE_LAST))
}

/// The menu fields the mod reasons about, for watching them change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: i32,
    pub screen: i32,
    pub closing: i32,
    pub action: i32,
    pub cursor: i32,
    pub second_cursor: i32,
    pub partner_cursor: i32,
    /// `+0x2C4`, `+0x2C5`, `+0x2C8`: the column preference, its saved copy,
    /// and whether the selection is on the personal item.
    pub flags: [u8; 3],
    /// `+0x289` and `+0x28B`: read by the partner-command panel and by the
    /// item confirm respectively; the second is the exchange gate.
    pub gates: [u8; 2],
    /// `[inventory manager]+0x30`: the mode the screen was opened in. Every
    /// action of the partner-command panel (phase 3) refuses while it is 3,
    /// which `0x005D76E0` sets and `prepare_inventory` clears.
    pub mode_of_screen: Option<i32>,
    /// `[inventory manager]+0x25`: the "partner within reach" flag the
    /// partner-half validation tests, and which sends the whole of phase 3
    /// down another path at `0x005E299E`.
    pub partner_near: Option<u8>,
}

pub fn snapshot() -> Option<Snapshot> {
    let menu = menu()?;
    let read = |offset: usize| crate::debug::memory::read_i32(menu + offset);
    let byte = |offset: usize| crate::debug::memory::read_array::<1>(menu + offset).map(|b| b[0]);

    Some(Snapshot {
        phase: read(OFFSET_PHASE)?,
        screen: read(OFFSET_SCREEN)?,
        closing: read(OFFSET_CLOSING)?,
        action: read(0x2B0)?,
        cursor: read(OFFSET_CURSOR)?,
        second_cursor: read(OFFSET_SECOND_CURSOR)?,
        partner_cursor: read(OFFSET_PARTNER_CURSOR)?,
        flags: [
            byte(OFFSET_COLUMN_PREFERENCE)?,
            byte(OFFSET_COLUMN_PREFERENCE + 1)?,
            byte(OFFSET_PERSONAL_CHOSEN)?,
        ],
        gates: [byte(0x289)?, byte(OFFSET_EXCHANGE)?],
        mode_of_screen: mode_of_screen(),
        partner_near: manager()
            .and_then(|m| crate::debug::memory::read_array::<1>(m + 0x25))
            .map(|b| b[0]),
    })
}

/// What the screen was opened for, `[inventory manager]+0x30`.
fn mode_of_screen() -> Option<i32> {
    crate::debug::memory::read_i32(manager()? + 0x30)
}

/// See `OFFSET_STEP`.
fn step_of_visit() -> Option<i32> {
    crate::debug::memory::read_i32(manager()? + OFFSET_STEP)
}

/// The inventory manager the script commands and the screen work on.
fn manager() -> Option<usize> {
    let holder = crate::hook::accessor::inventory_holder()?;
    let manager = crate::debug::memory::read_i32(holder)?;
    usize::try_from(manager).ok().filter(|m| *m != 0)
}

/// Writes the slot the action submenu will work on, in place of the game's
/// own `mov [edi+0x2B8], eax`. When the selection was pulled off a tail, the
/// cursor itself moves onto the head and the column is remembered, exactly
/// as the game's up-move does at `0x005E2066`.
///
/// # Safety
/// `menu` must be the live menu object; the caller is the game's own confirm
/// path, on the game's thread.
pub unsafe fn save_confirmed_slot(menu: usize, slot: i32, pulled: bool) {
    ((menu + OFFSET_SECOND_CURSOR) as *mut i32).write_volatile(slot);

    if pulled {
        ((menu + OFFSET_CURSOR) as *mut i32).write_volatile(slot);
        ((menu + OFFSET_COLUMN_PREFERENCE) as *mut u8).write_volatile(1);
    }
}

/// The selections the list keeps, one for each thing being chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    /// In the played half, `+0x2B4`.
    Played,
    /// The second item of a Combine, `+0x2B8`.
    Second,
    /// In the partner's half, `+0x2BC`.
    OtherHalf,
}

impl Selection {
    /// The slot it is on, from zero.
    pub fn slot(self) -> Option<i32> {
        crate::debug::memory::read_i32(menu()? + self.fields().0)
    }

    /// Where its slot is kept, and the byte that says it belongs in the right
    /// column.
    fn fields(self) -> (usize, usize) {
        match self {
            Selection::Played => (OFFSET_CURSOR, OFFSET_COLUMN_PREFERENCE),
            Selection::Second => (OFFSET_SECOND_CURSOR, OFFSET_COLUMN_PREFERENCE + 1),
            Selection::OtherHalf => (OFFSET_PARTNER_CURSOR, OFFSET_COLUMN_PREFERENCE + 2),
        }
    }
}

/// Moves a selection from slot `from` to the one on its left: off the tail of
/// a two-slot item and onto its head.
///
/// The game's step up does this by itself (`0x005E2066`) and remembers the
/// column (`+0x2C4`). Its step down does not look, and a window sliding under
/// a still selection can leave it on a tail as well. The actions opened there
/// are the filler's: Examine asks for the data of item 180, which has none
/// (`0x005F5ABE`), and that ends the game. Done here the way the game does it,
/// so its next step behaves as if it had pulled the selection itself.
///
/// Only if it is still on `from`. Both the game's thread and the mod's own
/// come here, and two of them pulling the same selection would take it one
/// slot too far.
///
/// # Safety
/// The inventory screen must be up, so the menu object is alive.
pub unsafe fn pull_left(selection: Selection, from: i32) {
    if from <= 0 {
        return;
    }
    let Some(menu) = live_menu() else { return };

    let (slot, column) = selection.fields();
    let slot = AtomicI32::from_ptr((menu + slot) as *mut i32);
    if slot.compare_exchange(from, from - 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
        ((menu + column) as *mut u8).write_volatile(1);
    }
}

/// Puts a selection on another row, where the item it was on is shown now.
/// The column is the same, so the byte that says which one it belongs in goes
/// on being true. Only if it is still on `from`, as above.
///
/// # Safety
/// As `pull_left`.
pub unsafe fn move_row(selection: Selection, from: i32, to: i32) {
    let Some(menu) = live_menu() else { return };

    let slot = AtomicI32::from_ptr((menu + selection.fields().0) as *mut i32);
    let _ = slot.compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst);
}

/// The state of this module's locks, for the hang report.
pub fn lock_states() -> [(&'static str, &'static str); 3] {
    use crate::debug::hang::describe_lock;
    [
        ("redraw request", describe_lock(&REQUESTED_AT)),
        ("slots on the panel", describe_lock(&PICTURED)),
        ("saved exchange flag", describe_lock(&SAVED_EXCHANGE)),
    ]
}

/// How many times the panel has been drawn.
pub fn draw_count() -> usize {
    DRAWS.load(Ordering::Relaxed)
}

/// Trampoline over the start of the panel drawing function.
///
/// # Safety
/// Reached only through the detour written over the first three instructions of
/// that function, so `ecx` holds the menu object. Those instructions are
/// re-executed here before control returns.
#[unsafe(naked)]
pub unsafe extern "C" fn draw_stub() {
    core::arch::naked_asm!(
        "pushfd",
        "pushad",
        "mov ebp, esp",
        "and esp, -16",
        "sub esp, 16",
        "mov [esp], ecx",
        "call {observe}",
        "mov esp, ebp",
        "popad",
        "popfd",
        // The three instructions this replaced.
        "sub esp, 8",
        "push esi",
        "mov esi, ecx",
        "jmp dword ptr [{continue_at}]",
        observe = sym observe,
        continue_at = sym CONTINUE,
    )
}

extern "C" fn observe(menu: usize) {
    let _ = std::panic::catch_unwind(|| {
        if menu != 0 && menu.is_multiple_of(4) {
            MENU.store(menu, Ordering::Relaxed);

            // Before any of the bags is read: a scroll that comes in between
            // then reads as one that came after.
            let in_view = InView::now();
            if let Ok(mut pictured) = PICTURED.lock() {
                *pictured = Some(in_view);
            }

            // The box lives in the partner's half, and that half is only drawn
            // and only interactive when the game thinks a partner is there.
            if crate::feature::item_box::is_open() {
                // Safety: this is the object the game is drawing against right
                // now, so it is alive and these are its own fields.
                unsafe { show_partner_half(menu) };
            } else {
                // Safety: the same object, on the game's thread.
                unsafe { show_partner_marks(menu) };
            }

            // Safety: as above.
            unsafe { update_lines(menu) };
        }

        let seen = DRAWS.fetch_add(1, Ordering::Relaxed);

        if seen < LOG_LIMIT {
            log_info!("Panel drawn ({}) against menu 0x{menu:08X}.", seen + 1);
        } else if seen == LOG_LIMIT {
            log_debug!("Panel draws: logged {LOG_LIMIT}, staying quiet from here.");
        }
    });
}

/// Clears the re-entry flag however the redraw ends.
struct RedrawGuard;

impl Drop for RedrawGuard {
    fn drop(&mut self) {
        REDRAWING.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A block of memory standing in for the menu object, recorded as the one
    /// the panel was drawn against.
    ///
    /// `MENU` is process-wide, so a test using this holds the registry's
    /// `serial` turn. Dropping it forgets the object, as closing down does.
    pub(crate) struct FakeMenu(Box<[u32; 0x200]>);

    impl FakeMenu {
        /// On show and about to open the list, with every cursor on the first
        /// slot.
        pub(crate) fn new() -> FakeMenu {
            let mut menu = FakeMenu(Box::new([0; 0x200]));
            menu.shown(true);
            LIST_WAS_UP.store(false, Ordering::Relaxed);
            MENU.store(menu.0.as_ptr() as usize, Ordering::Relaxed);
            menu
        }

        fn shown(&mut self, shown: bool) {
            self.put(OFFSET_SHOWN, i32::from(shown));
        }

        /// The screen running and the reason for closing it, as the game
        /// writes the two.
        pub(crate) fn screen(&mut self, screen: i32, closing: i32) {
            self.put(OFFSET_SCREEN, screen);
            self.put(OFFSET_CLOSING, closing);
        }

        fn put(&mut self, offset: usize, value: i32) {
            self.0[offset / 4] = value as u32;
        }

        pub(crate) fn phase(&mut self, phase: i32) {
            self.put(OFFSET_PHASE, phase);
        }

        pub(crate) fn cursor(&mut self, slot: i32) {
            self.put(OFFSET_CURSOR, slot);
        }

        pub(crate) fn second_cursor(&mut self, slot: i32) {
            self.put(OFFSET_SECOND_CURSOR, slot);
        }

        pub(crate) fn partner_cursor(&mut self, slot: i32) {
            self.put(OFFSET_PARTNER_CURSOR, slot);
        }

        /// The selection on the personal item instead of on a slot.
        pub(crate) fn personal(&mut self, chosen: bool) {
            self.put(OFFSET_PERSONAL_CHOSEN, i32::from(chosen));
        }

        /// The object itself, for code that is handed it in a register.
        #[cfg(feature = "itembox")]
        pub(crate) fn object(&mut self) -> *mut u32 {
            self.0.as_mut_ptr()
        }
    }

    impl Drop for FakeMenu {
        fn drop(&mut self) {
            MENU.store(0, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_first_item_outside_the_bag_names_no_slot() {
        // The list, by itself or with the box, and whatever else opens it.
        for mode in [None, Some(0), Some(3)] {
            assert!(names_a_slot(Some(0), mode), "{mode:?}");
            assert!(names_a_slot(None, mode), "{mode:?}");
            assert!(!names_a_slot(Some(1), mode), "the personal item, {mode:?}");
        }
        // Something being taken.
        for mode in [1, 2] {
            assert!(is_for_taking(Some(mode)));
            assert!(!names_a_slot(Some(0), Some(mode)));
        }

        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();
        assert!(first_item_is_in_the_bag());
        menu.personal(true);
        assert!(!first_item_is_in_the_bag());
        // The bytes around it are not it.
        menu.put(OFFSET_PERSONAL_CHOSEN, 0x0100);
        menu.put(OFFSET_COLUMN_PREFERENCE, 0x01010101);
        assert!(first_item_is_in_the_bag());
    }

    /// Each selection has a slot and a byte of its own, and the game's thread
    /// and the mod's may both have seen the same one on a tail.
    #[test]
    fn a_selection_is_pulled_off_a_tail_once_and_alone() {
        let _turn = crate::store::registry::tests::serial();
        let columns = OFFSET_COLUMN_PREFERENCE / 4;

        for (selection, field, column) in [
            (Selection::Played, 0x2B4, 0x0000_0001),
            (Selection::Second, 0x2B8, 0x0000_0100),
            (Selection::OtherHalf, 0x2BC, 0x0001_0000),
        ] {
            let mut menu = FakeMenu::new();
            menu.phase(PHASE_BROWSING);
            for each in [0x2B4, 0x2B8, 0x2BC] {
                menu.put(each, 5);
            }
            assert_eq!(selection.slot(), Some(5));

            unsafe {
                pull_left(selection, 5);
                pull_left(selection, 5);
            }

            assert_eq!(selection.slot(), Some(4), "{selection:?}");
            assert_eq!(menu.0[columns], column, "{selection:?} belongs in the right column");
            for other in [0x2B4, 0x2B8, 0x2BC].into_iter().filter(|other| *other != field) {
                assert_eq!(menu.0[other / 4], 5, "{selection:?} took +0x{other:X} along");
            }

            // Nothing to the left of the first slot.
            menu.put(field, 0);
            unsafe { pull_left(selection, 0) };
            assert_eq!(selection.slot(), Some(0));
        }
    }

    /// With the screen gone there is no selection to touch.
    #[test]
    fn nothing_is_pulled_on_a_screen_that_is_gone() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();
        menu.phase(PHASE_LAST + 1);
        menu.cursor(3);

        unsafe { pull_left(Selection::Played, 3) };

        assert_eq!(menu.0[OFFSET_CURSOR / 4], 3);
    }

    /// Every phase in which the state machine keeps a slot number for later:
    /// the browsing, the submenu, the exchange, both halves of "leave this
    /// here?" and the second item of a Combine. Closed and opening are the
    /// only two that belong to the world.
    #[test]
    fn only_closed_and_opening_give_the_window_back_to_the_world() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();

        for phase in 0..=PHASE_LAST {
            menu.phase(phase);
            assert_eq!(screen_holds_the_window(), phase >= 2, "phase {phase}");
        }
    }

    const EXAMINE: i32 = 1;
    const PARTNER_COMMANDS: i32 = 3;
    const FILES: i32 = 4;
    const PERSONAL_ITEM: i32 = 5;
    const NOT_CLOSING: i32 = 0;
    pub(crate) const BACK_TO_THE_WORLD: i32 = 3;

    /// Every way the list goes away for good, with every phase it can be in
    /// when it does. Being opened again comes with the reason already back at
    /// zero (`0x005D9060`) and the rest as it was left.
    #[test]
    fn a_phase_left_behind_is_not_an_open_inventory() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();

        let gone = [
            (SCREEN_TAKING, NOT_CLOSING),
            (SCREEN_FADING, BACK_TO_THE_WORLD),
            (SCREEN_GONE, BACK_TO_THE_WORLD),
            (SCREEN_GONE, NOT_CLOSING),
        ];
        for (screen, closing) in gone {
            for left in 1..=PHASE_LAST {
                menu.phase(left);
                menu.screen(SCREEN_LIST, NOT_CLOSING);
                assert_eq!(phase(), Some(left));

                menu.screen(screen, closing);
                assert_eq!(phase(), Some(PHASE_CLOSED), "phase {left} on screen {screen}, closing {closing}");
                assert!(!is_open() && !screen_holds_the_window());
            }
        }
    }

    /// The box lives for as long as `is_open` says so, and the player can look
    /// at the map without losing it.
    #[test]
    fn the_list_waits_for_its_own_screens_the_map_and_the_options() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();

        let waiting = [
            (SCREEN_LIST, NOT_CLOSING),
            (EXAMINE, NOT_CLOSING),
            (PARTNER_COMMANDS, NOT_CLOSING),
            (FILES, NOT_CLOSING),
            (PERSONAL_ITEM, NOT_CLOSING),
            (SCREEN_FADING, CLOSING_FOR_THE_MAP),
            (SCREEN_GONE, CLOSING_FOR_THE_MAP),
            (SCREEN_FADING, CLOSING_FOR_THE_OPTIONS),
            (SCREEN_GONE, CLOSING_FOR_THE_OPTIONS),
        ];
        for (screen, closing) in waiting {
            for at in 1..=PHASE_LAST {
                menu.phase(at);
                menu.screen(screen, closing);
                assert_eq!(phase(), Some(at), "phase {at} on screen {screen}, closing {closing}");
            }
        }
    }

    /// The map opened straight from the room never shows the list, and on its
    /// way out zeroes the two fields that said how the list was left
    /// (`0x005D8531`). The phase is still there.
    #[test]
    fn a_screen_that_is_not_on_show_is_closed_whatever_its_fields_say() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();
        menu.phase(5);
        assert!(is_open());

        menu.shown(false);
        assert_eq!(phase(), Some(PHASE_CLOSED));
        assert_eq!(super::menu(), Some(menu.0.as_ptr() as usize), "and the menu is not taken for gone");
    }

    /// The same fields in the same step, watched in a running game: the list
    /// back from the map, and the screen being opened after a phase was left
    /// behind and the map looked at from the room.
    #[test]
    fn the_step_that_shows_the_screen_goes_by_what_came_before() {
        let fields = Fields { shown: true, screen: SCREEN_LIST, phase: 3, closing: NOT_CLOSING };

        assert!(list_is_up(fields, Some(STEP_SHOWING), true));
        assert!(!list_is_up(fields, Some(STEP_SHOWING), false));

        for step in [Some(STEP_SHOWING + 1), Some(STEP_SHOWING + 2), None] {
            assert!(list_is_up(fields, step, false), "step {step:?}");
        }
    }

    /// Each look leaves for the next one what it saw.
    #[test]
    fn a_look_at_the_phase_is_remembered() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();
        let was_up = || LIST_WAS_UP.load(Ordering::Relaxed);

        menu.phase(3);
        phase();
        assert!(was_up());
        menu.screen(SCREEN_GONE, BACK_TO_THE_WORLD);
        phase();
        assert!(!was_up());

        menu.screen(SCREEN_LIST, NOT_CLOSING);
        phase();
        assert!(was_up());
        menu.phase(PHASE_CLOSED);
        phase();
        assert!(!was_up());

        menu.phase(3);
        phase();
        menu.cursor(782_761_984);
        phase();
        assert!(!was_up(), "a menu that is gone was not up");

        let mut menu = FakeMenu::new();
        menu.phase(3);
        phase();
        forget_menu();
        assert!(!was_up(), "nor one that was forgotten");
    }

    /// Going right from the last slot writes 6 or 7 before 0, and going left
    /// from the first writes -1 before 5. The mod's own thread can read any
    /// of them, and none means that the menu is gone.
    #[test]
    fn a_cursor_on_its_way_round_does_not_lose_the_menu() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();
        menu.phase(PHASE_BROWSING);

        for cursor in -1..=7 {
            menu.cursor(cursor);
            menu.partner_cursor(cursor);
            assert_eq!(phase(), Some(PHASE_BROWSING), "cursor {cursor}");
        }

        menu.cursor(782_761_984);
        assert_eq!(phase(), None);
        assert_eq!(super::menu(), None);
    }

    // --- Pictures and items on the same page ---

    use crate::store::registry;
    use crate::store::registry::tests::{fresh_owner, serial, view_of, FIRST, SECOND};

    static FAKE_DRAWS: AtomicUsize = AtomicUsize::new(0);
    static DRAWING: AtomicBool = AtomicBool::new(false);
    static DRAWN_INSIDE_A_DRAW: AtomicBool = AtomicBool::new(false);
    /// Set to have the player scroll while the next draw is under way.
    static SCROLL_MEANWHILE: AtomicBool = AtomicBool::new(false);

    /// Stands in for the game's drawing function: goes through the hook over
    /// its entry, then asks for the bags, which lands in the redraw again.
    extern "C" fn fake_draw() {
        FAKE_DRAWS.fetch_add(1, Ordering::Relaxed);
        if DRAWING.swap(true, Ordering::Relaxed) {
            DRAWN_INSIDE_A_DRAW.store(true, Ordering::Relaxed);
        }

        observe(super::menu().unwrap());
        if SCROLL_MEANWHILE.swap(false, Ordering::Relaxed) {
            registry::scroll_offset(FIRST, 1);
            request_redraw();
        }
        a_bag_is_asked_for();
        DRAWING.store(false, Ordering::Relaxed);
    }

    fn a_bag_is_asked_for() {
        // Safety: the drawing function is the one above.
        unsafe { redraw_if_needed() };
    }

    /// Both characters' bags on the panel just drawn, with the fake drawing
    /// function in place until this is dropped.
    struct Panel {
        menu: FakeMenu,
        _turn: std::sync::MutexGuard<'static, ()>,
    }

    impl Panel {
        fn drawn() -> Panel {
            let turn = serial();
            let owner = fresh_owner();
            view_of(owner, FIRST);
            view_of(owner, SECOND);

            let panel = Panel { menu: FakeMenu::new(), _turn: turn };
            set_draw(fake_draw as extern "C" fn() as usize);
            take_request();
            observe(super::menu().unwrap());
            FAKE_DRAWS.store(0, Ordering::Relaxed);
            panel
        }

        /// How often the panel is drawn over the next few frames.
        fn draws(&self) -> usize {
            (0..3).for_each(|_| a_bag_is_asked_for());
            FAKE_DRAWS.swap(0, Ordering::Relaxed)
        }
    }

    impl Drop for Panel {
        fn drop(&mut self) {
            set_draw(0);
        }
    }

    /// The first item of a Combine chosen, a scroll in search of the second,
    /// and a change of mind. The window goes back to where it was; the panel
    /// went on showing the page of the scroll, and the cursor on the picture
    /// of the hookshot worked on the handgun.
    #[test]
    fn a_combine_given_up_after_a_scroll_gets_its_pictures_back() {
        let mut panel = Panel::drawn();
        panel.menu.phase(PHASE_SECOND_ITEM);
        panel.menu.cursor(2);

        assert!(registry::pin_row(FIRST, 1));
        assert_eq!(panel.draws(), 0, "holding a row shows nothing else");

        assert!(registry::scroll_offset(FIRST, 2));
        assert_eq!(panel.draws(), 1);

        panel.menu.phase(6);
        assert_eq!(registry::unpin(FIRST, Some(2)), Some(2));
        assert_eq!(panel.draws(), 1);
    }

    #[test]
    fn a_window_that_stays_put_is_not_drawn_again() {
        let mut panel = Panel::drawn();
        for at in 0..=PHASE_LAST {
            panel.menu.phase(at);
            assert_eq!(panel.draws(), 0, "phase {at}");
        }
    }

    /// The question about the item in the room looks for a free slot on every
    /// page. The list that "Use" brings up finds the window where that left
    /// it, and pictures from when the screen opened.
    #[test]
    fn the_list_over_an_item_being_taken_shows_the_page_it_works_on() {
        let mut panel = Panel::drawn();
        panel.menu.screen(SCREEN_TAKING, NOT_CLOSING);
        registry::scroll_offset(FIRST, 2);
        assert_eq!(panel.draws(), 0, "nothing to choose from yet");

        panel.menu.screen(SCREEN_LIST, NOT_CLOSING);
        panel.menu.phase(5);
        assert_eq!(panel.draws(), 1);
    }

    /// The panel is not drawn over a screen that has taken its place, nor over
    /// one that is not there; the list is put right when it is back.
    #[test]
    fn the_panel_is_only_drawn_again_with_the_list_on_screen() {
        let mut panel = Panel::drawn();
        panel.menu.phase(6);
        registry::scroll_offset(SECOND, 1);

        for screen in [EXAMINE, PARTNER_COMMANDS, FILES, PERSONAL_ITEM, SCREEN_FADING, SCREEN_GONE] {
            for closing in [NOT_CLOSING, CLOSING_FOR_THE_MAP, CLOSING_FOR_THE_OPTIONS, BACK_TO_THE_WORLD] {
                panel.menu.screen(screen, closing);
                assert_eq!(panel.draws(), 0, "screen {screen}, closing {closing}");
            }
        }

        panel.menu.screen(SCREEN_LIST, NOT_CLOSING);
        for not_yet in [PHASE_CLOSED, 1] {
            panel.menu.phase(not_yet);
            assert_eq!(panel.draws(), 0, "phase {not_yet}");
        }

        panel.menu.phase(6);
        assert_eq!(panel.draws(), 1);
    }

    /// Asked for is asked for, moved or not, and once.
    #[test]
    fn a_redraw_that_was_asked_for_is_made_once() {
        let mut panel = Panel::drawn();
        panel.menu.phase(PHASE_BROWSING);

        request_redraw();
        assert_eq!(panel.draws(), 1);

        registry::scroll_offset(FIRST, 1);
        request_redraw();
        assert_eq!(panel.draws(), 1);
    }

    /// The polling thread scrolls whenever the player does. The draw under
    /// way has read half of the slots by then, so it is made again, after it.
    #[test]
    fn a_scroll_in_the_middle_of_a_draw_is_drawn_right_after_it() {
        let mut panel = Panel::drawn();
        panel.menu.phase(PHASE_BROWSING);

        SCROLL_MEANWHILE.store(true, Ordering::Relaxed);
        request_redraw();
        assert_eq!(panel.draws(), 2);
        assert!(!DRAWN_INSIDE_A_DRAW.swap(false, Ordering::Relaxed));
    }

    #[cfg(feature = "itembox")]
    #[test]
    fn the_box_is_drawn_again_when_its_window_moves() {
        use crate::feature::item_box;

        let mut panel = Panel::drawn();
        item_box::enable(24);
        panel.menu.phase(PHASE_BROWSING);
        assert_eq!(panel.draws(), 0);

        item_box::open_from_typewriter();
        assert_eq!(panel.draws(), 1, "the box in place of the partner");
        assert!(item_box::scroll(1));
        assert_eq!(panel.draws(), 1);

        item_box::abandon();
        assert_eq!(panel.draws(), 1, "the partner in place of the box");
        item_box::switch_off();
    }

    /// Three stand-ins for text nodes, and lines that hang on them.
    fn three_nodes(flags: u32) -> ([Box<[u32; 0x60]>; 3], Lines) {
        let mut nodes = [(); 3].map(|()| Box::new([0u32; 0x60]));
        for node in &mut nodes {
            // Any address inside the game's image passes for a vtable.
            node[0] = 0x00D2_6678;
            node[0x54 / 4] = flags;
        }

        let lines = Lines {
            menu: 0,
            nodes: nodes.each_mut().map(|node| node.as_mut_ptr() as usize),
            failed: false,
            said: [String::new(), String::new(), "7-12 / 12".to_string()],
            spots: DEFAULT_SPOTS,
            file_seen: None,
        };
        (nodes, lines)
    }

    /// The flags the game left on the counter after closing and opening the
    /// inventory on the same page, read in a running game: drawn, not active.
    #[test]
    fn a_counter_that_reads_the_same_lights_up_when_the_screen_opens_again() {
        const DRAWN: u32 = 0x1;
        const ACTIVE: u32 = 0x8;
        let (_nodes, mut lines) = three_nodes(0x0081_0013);
        let flags = |lines: &Lines, line: usize| {
            crate::debug::memory::read_i32(lines.nodes[line] + 0x54).unwrap() as u32
        };

        let same = lines.said.clone();
        // Safety: the nodes above stand in for the game's.
        unsafe { say(&mut lines, same) };
        assert_eq!(flags(&lines, BAG_PAGE) & (DRAWN | ACTIVE), DRAWN | ACTIVE);
        assert_eq!(flags(&lines, TITLE) & DRAWN, 0, "a line with nothing to say stays off");

        // Safety: as above.
        unsafe { say(&mut lines, Default::default()) };
        assert_eq!(flags(&lines, BAG_PAGE) & DRAWN, 0);
        assert!(lines.said[BAG_PAGE].is_empty(), "so coming back writes it again");
    }

    const OPENED_NORMALLY: Option<i32> = Some(0);

    #[test]
    fn the_counter_leaves_the_middle_to_the_screens_that_use_it() {
        let submenu = Some(6);

        for screen in [EXAMINE, PARTNER_COMMANDS, FILES, PERSONAL_ITEM] {
            assert!(!list_has_the_middle(submenu, Some(screen), OPENED_NORMALLY), "screen {screen}");
        }
        for screen in [Some(SCREEN_LIST), Some(SCREEN_FADING), None] {
            assert!(list_has_the_middle(submenu, screen, OPENED_NORMALLY), "screen {screen:?}");
        }
    }

    /// The fields as the draw that opens the screen finds them: what the last
    /// visit left, by "Exit" or by another way out, and what there is before
    /// any.
    #[test]
    fn the_draw_that_opens_the_screen_goes_by_what_it_was_opened_for() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();

        for (left, screen) in [(PHASE_CLOSED, SCREEN_GONE), (5, SCREEN_GONE), (PHASE_CLOSED, SCREEN_LIST)] {
            menu.phase(left);
            menu.screen(screen, NOT_CLOSING);

            for taking in [1, 2] {
                assert!(!list_has_the_middle(phase(), Some(screen), Some(taking)), "{left} {screen} for {taking}");
            }
            for list in [Some(0), Some(3), Some(4), Some(5), Some(6), None] {
                assert!(list_has_the_middle(phase(), Some(screen), list), "{left} {screen} for {list:?}");
            }
        }
    }

    /// "Use" and back: the phase stays where the list left it, and the picture
    /// of the item has the middle again.
    #[test]
    fn the_counter_goes_away_when_the_item_being_taken_comes_back() {
        let _turn = crate::store::registry::tests::serial();
        let mut menu = FakeMenu::new();
        let address = menu.0.as_ptr() as usize;

        menu.phase(5);
        assert!(has_lines_to_keep(address));
        assert!(list_has_the_middle(phase(), Some(SCREEN_LIST), Some(1)));

        menu.screen(SCREEN_TAKING, NOT_CLOSING);
        assert!(has_lines_to_keep(address));
        assert!(!list_has_the_middle(phase(), Some(SCREEN_TAKING), Some(1)));

        // On the way out they stay as they are until the screen is gone.
        menu.screen(SCREEN_FADING, BACK_TO_THE_WORLD);
        assert!(!has_lines_to_keep(address));

        menu.screen(SCREEN_TAKING, NOT_CLOSING);
        menu.shown(false);
        assert!(!has_lines_to_keep(address));
    }

    #[test]
    fn another_screen_is_looked_at_on_the_first_call() {
        let looks = Looks::new();
        let count = |screen: i32, calls: usize| (0..calls).filter(|_| looks.due(screen)).count();

        assert_eq!(count(SCREEN_LIST, 1), 1);
        assert_eq!(count(SCREEN_LIST, 7), 0);
        assert_eq!(count(SCREEN_LIST, 80), 10);

        // The first call of the eight has just gone by.
        assert_eq!(count(SCREEN_LIST, 1), 1);
        assert_eq!(count(SCREEN_TAKING, 1), 1);
        assert_eq!(count(SCREEN_TAKING, 6), 0);
    }

    /// Making room for the item being taken leaves its picture for the list
    /// (`0x005E1723`), and the mode stays what it was.
    #[test]
    fn the_counter_is_there_when_the_list_opens_over_an_item_being_taken() {
        for phase in 1..=PHASE_LAST {
            assert!(list_has_the_middle(Some(phase), Some(SCREEN_LIST), Some(1)), "phase {phase}");
        }
    }
}
