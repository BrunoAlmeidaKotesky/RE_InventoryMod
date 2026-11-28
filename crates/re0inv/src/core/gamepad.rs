//! Reading a controller, without depending on one being there.
//!
//! XInput lives in a DLL whose exact name changes between Windows versions.
//! Linking against it directly would mean this mod fails to load at all on a
//! machine that has a different one, which is a bad trade for an input method
//! that is optional. So it is looked up at runtime and simply absent if it is
//! not there.
//!
//! This reads the controller directly rather than going through the game's own
//! input handling. That is the cruder of the two options: it does not respect
//! the player's button bindings, and it does not know whether a menu is even
//! open. Doing it properly means hooking the game's input, which needs an
//! understanding of the menu that this project does not have yet.

use std::ffi::c_void;

use crate::core::logging::{log_debug, log_info};
use crate::win32::{GetProcAddress, LoadLibraryA};

/// Names to try, newest first. Windows 10 and 11 ship `xinput1_4`.
const CANDIDATES: [&[u8]; 3] = [b"xinput1_4.dll\0", b"xinput1_3.dll\0", b"xinput9_1_0.dll\0"];

/// `XInputGetState` returns this when the pad in that slot is not connected.
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

/// Controllers XInput can report on.
const MAX_PADS: u32 = 4;

/// Thumbstick clicks. The shoulder buttons are already spoken for in this
/// game, and a scroll binding that fights an existing one is worse than none.
/// Down on the d-pad. Up is deliberately not used: the game already moves to
/// the tabs above the panel when the top row is pressed against.
pub const BUTTON_DPAD_DOWN: u16 = 0x0002;

/// Clicking the right stick. Scrolls a row regardless of where the selection
/// is, as a way through the list that does not depend on reading the cursor.
pub const BUTTON_RIGHT_THUMB: u16 = 0x0080;

/// Clicking the left stick. Shows the item box, the pair to the key that does
/// the same. Neither stick click is used by the game.
pub const BUTTON_LEFT_THUMB: u16 = 0x0040;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Gamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct State {
    packet: u32,
    gamepad: Gamepad,
}

type XInputGetState = unsafe extern "system" fn(u32, *mut State) -> u32;

pub struct Controller {
    get_state: XInputGetState,
}

impl Controller {
    /// Finds XInput, or `None` if this machine has none of the known versions.
    pub fn load() -> Option<Controller> {
        for name in CANDIDATES {
            let module = unsafe { LoadLibraryA(name.as_ptr()) };
            if module.is_null() {
                continue;
            }

            let symbol = unsafe { GetProcAddress(module, c"XInputGetState".as_ptr() as *const u8) };
            let Some(symbol) = symbol else { continue };

            log_info!(
                "Controller support through {}.",
                String::from_utf8_lossy(&name[..name.len() - 1])
            );

            // Safety: the symbol came from XInput, so it has that signature.
            let get_state: XInputGetState = unsafe { std::mem::transmute(symbol) };
            return Some(Controller { get_state });
        }

        log_debug!("No XInput library found; controller input is off.");
        None
    }

    /// How far the left stick is pushed vertically, on any connected pad.
    ///
    /// Reported so the stick works for menu navigation the way the d-pad does;
    /// the game accepts either.
    pub fn left_stick_y(&self) -> i16 {
        let mut furthest = 0i16;

        for pad in 0..MAX_PADS {
            let mut state = State::default();
            if unsafe { (self.get_state)(pad, &mut state) } == ERROR_DEVICE_NOT_CONNECTED {
                continue;
            }

            if state.gamepad.thumb_ly.unsigned_abs() > furthest.unsigned_abs() {
                furthest = state.gamepad.thumb_ly;
            }
        }

        furthest
    }

    /// Buttons held on any connected controller.
    ///
    /// The pads are merged rather than tracked separately: which one the player
    /// is holding does not matter, only that a button is down.
    pub fn buttons(&self) -> u16 {
        let mut held = 0;

        for pad in 0..MAX_PADS {
            let mut state = State::default();
            let result = unsafe { (self.get_state)(pad, &mut state) };

            if result == ERROR_DEVICE_NOT_CONNECTED {
                continue;
            }

            held |= state.gamepad.buttons;
        }

        held
    }
}

/// Silences the unused warning for a type only used through a raw pointer.
#[allow(dead_code)]
fn _unused(_: *mut c_void) {}

/// How long a stick click waits to see whether the other stick follows.
pub const CHORD_WINDOW: std::time::Duration = std::time::Duration::from_millis(150);

/// What the stick clicks amount to on one look at the controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StickClicks {
    /// The left stick was clicked on its own.
    pub left: bool,
    /// The right stick was clicked on its own.
    pub right: bool,
    /// Both were clicked together.
    pub both: bool,
}

/// Tells one stick clicked from both clicked together.
///
/// Each stick has an action of its own, and the two together are a third. A
/// player pressing both never lands them on the same look, so acting on the
/// first press at once would run that stick's own action every time the pair
/// was meant. A lone click is therefore held back for `CHORD_WINDOW`; if the
/// other stick comes down inside it, the pair is reported and neither single
/// is. With no pair to watch for, nothing is held back.
#[derive(Default)]
pub struct Sticks {
    left_was_down: bool,
    right_was_down: bool,
    left_since: Option<std::time::Instant>,
    right_since: Option<std::time::Instant>,
    pair_reported: bool,
}

impl Sticks {
    /// `watch_for_pair` says whether both together mean anything right now.
    pub fn look(
        &mut self,
        left_down: bool,
        right_down: bool,
        now: std::time::Instant,
        watch_for_pair: bool,
    ) -> StickClicks {
        let mut clicks = StickClicks::default();
        let window = if watch_for_pair { CHORD_WINDOW } else { std::time::Duration::ZERO };

        if left_down && !self.left_was_down {
            self.left_since = Some(now);
        }
        if right_down && !self.right_was_down {
            self.right_since = Some(now);
        }
        self.left_was_down = left_down;
        self.right_was_down = right_down;

        if watch_for_pair && left_down && right_down {
            if !self.pair_reported {
                self.pair_reported = true;
                clicks.both = true;
            }
            // Whatever either was waiting to do alone, it was half of this.
            self.left_since = None;
            self.right_since = None;
            return clicks;
        }

        if !left_down && !right_down {
            self.pair_reported = false;
        }

        // A stick still held after the pair is not a new click of its own.
        if self.pair_reported {
            self.left_since = None;
            self.right_since = None;
            return clicks;
        }

        if self.left_since.is_some_and(|since| now.duration_since(since) >= window) {
            self.left_since = None;
            clicks.left = true;
        }
        if self.right_since.is_some_and(|since| now.duration_since(since) >= window) {
            self.right_since = None;
            clicks.right = true;
        }

        clicks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const LEFT: StickClicks = StickClicks { left: true, right: false, both: false };
    const RIGHT: StickClicks = StickClicks { left: false, right: true, both: false };
    const BOTH: StickClicks = StickClicks { left: false, right: false, both: true };
    const NOTHING: StickClicks = StickClicks { left: false, right: false, both: false };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn with_no_pair_to_watch_for_a_click_acts_at_once() {
        let mut sticks = Sticks::default();
        let t = Instant::now();

        assert_eq!(sticks.look(false, true, t, false), RIGHT);
        // Held: one click, not one per look.
        assert_eq!(sticks.look(false, true, t + ms(40), false), NOTHING);
        assert_eq!(sticks.look(false, false, t + ms(80), false), NOTHING);
        assert_eq!(sticks.look(true, false, t + ms(120), false), LEFT);
    }

    #[test]
    fn a_lone_click_acts_once_the_other_stick_has_not_followed() {
        let mut sticks = Sticks::default();
        let t = Instant::now();

        assert_eq!(sticks.look(true, false, t, true), NOTHING);
        assert_eq!(sticks.look(true, false, t + ms(80), true), NOTHING);
        assert_eq!(sticks.look(true, false, t + CHORD_WINDOW, true), LEFT);
        assert_eq!(sticks.look(true, false, t + CHORD_WINDOW + ms(40), true), NOTHING);
    }

    /// A quick tap, released before the wait is over, still counts.
    #[test]
    fn a_tap_shorter_than_the_wait_is_not_lost() {
        let mut sticks = Sticks::default();
        let t = Instant::now();

        assert_eq!(sticks.look(false, true, t, true), NOTHING);
        assert_eq!(sticks.look(false, false, t + ms(40), true), NOTHING);
        assert_eq!(sticks.look(false, false, t + CHORD_WINDOW, true), RIGHT);
    }

    /// The case the wait exists for: the second stick a moment after the
    /// first. One pair, and neither stick's own action.
    #[test]
    fn both_together_are_the_pair_and_nothing_else() {
        let mut sticks = Sticks::default();
        let t = Instant::now();

        assert_eq!(sticks.look(true, false, t, true), NOTHING);
        assert_eq!(sticks.look(true, true, t + ms(80), true), BOTH);
        // Held: reported once.
        assert_eq!(sticks.look(true, true, t + ms(120), true), NOTHING);
        // One let go first: the other is not a click of its own.
        assert_eq!(sticks.look(true, false, t + ms(400), true), NOTHING);
        assert_eq!(sticks.look(false, false, t + ms(440), true), NOTHING);
        // And nothing left over fires later.
        assert_eq!(sticks.look(false, false, t + ms(900), true), NOTHING);
    }

    #[test]
    fn after_a_pair_the_sticks_work_alone_again() {
        let mut sticks = Sticks::default();
        let t = Instant::now();

        sticks.look(true, true, t, true);
        sticks.look(false, false, t + ms(100), true);

        assert_eq!(sticks.look(false, true, t + ms(200), true), NOTHING);
        assert_eq!(sticks.look(false, true, t + ms(200) + CHORD_WINDOW, true), RIGHT);
    }
}
