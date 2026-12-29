//! Installing and removing our code in the game's.
//!
//! Everything installed goes through the registry here, so there is always one
//! place that knows what has been changed and can put it back.

pub mod accessor;
pub mod bag;
pub mod confirm;
pub mod cursor;
pub mod detour;
pub mod edge;
pub mod frame;
pub mod label;
pub mod panel;
pub mod partner_equip;
pub mod patch;
pub mod reload;
pub mod search;
pub mod stack;
pub mod step;
pub mod tally;
pub mod tidy;

use std::sync::Mutex;

use crate::core::logging::{log_info, log_warn};
use crate::game::addresses::Addresses;
use detour::Detour;

/// Everything installed, kept alive for the life of the process.
///
/// The registry has to outlive the thread that installed it, because the hooks
/// it describes are still in the game's code either way. Dropping it would only
/// lose the ability to undo them.
static INSTALLED: Mutex<Option<Hooks>> = Mutex::new(None);

/// Everything this mod has patched into the game.
#[derive(Default)]
pub struct Hooks {
    detours: Vec<Detour>,
    /// Mid-function patches, reverted in reverse order after the detours.
    patches: Vec<crate::hook::patch::Patch>,
}

impl Hooks {
    pub const fn new() -> Hooks {
        Hooks {
            detours: Vec::new(),
            patches: Vec::new(),
        }
    }

    /// Redirects a game function, recording it so it can be undone.
    ///
    /// Returns whether it took. A failure is logged and skipped rather than
    /// aborting: one hook that does not install leaves a feature broken, while
    /// giving up halfway leaves the game half-patched, which is worse.
    ///
    /// # Safety
    /// See `Detour::install`.
    pub unsafe fn detour(
        &mut self,
        name: &'static str,
        target: usize,
        replacement: usize,
        expected: &[u8],
    ) -> bool {
        match Detour::install_over(name, target, replacement, expected) {
            Some(detour) => {
                self.detours.push(detour);
                true
            }
            None => {
                log_warn!("{name} could not be hooked; that feature will not work.");
                false
            }
        }
    }

    pub fn len(&self) -> usize {
        self.detours.len() + self.patches.len()
    }

    /// Restores every patched byte.
    ///
    /// # Safety
    /// The game module must still be mapped.
    pub unsafe fn remove_all(&mut self) {
        for detour in self.detours.iter().rev() {
            if !detour.remove() {
                log_warn!("{} left installed.", detour.name());
            }
        }

        for patch in self.patches.iter().rev() {
            patch.revert();
        }

        log_info!("Removed {} hook(s).", self.len());
        self.detours.clear();
        self.patches.clear();
    }
}

/// Installs every hook this build supports.
///
/// Returns the registry so the caller keeps ownership: reverting has to be
/// possible, and a registry that lives in a global outlives the ability to
/// reason about when it is safe to touch.
///
/// # Safety
/// The game module must be mapped and its code section decrypted, and the
/// addresses must belong to the build actually running.
pub unsafe fn install_all(addresses: &Addresses) -> Hooks {
    let mut hooks = Hooks::new();

    // `push ebx; push esi; xor esi, esi; xor ...`
    const COUNT_EMPTY_PROLOGUE: [u8; 5] = [0x53, 0x56, 0x33, 0xF6, 0x33];
    // `push esi; xor esi, esi; push edi; lea ...`
    const FIRST_EMPTY_PROLOGUE: [u8; 5] = [0x56, 0x33, 0xF6, 0x57, 0x8D];
    // `sub esp, 8; push esi; mov ...`, shared by both bag accessors.
    const ACCESSOR_PROLOGUE: [u8; 5] = [0x83, 0xEC, 0x08, 0x56, 0x8B];

    // The accessors come first. Everything else in the mod works on a bag the
    // game was handed, and until these are in place that is the game's own.
    accessor::set_addresses(addresses);

    hooks.detour(
        "Inventory::player_bag",
        addresses.player_bag,
        accessor::player_bag_stub as unsafe extern "C" fn() as usize,
        &ACCESSOR_PROLOGUE,
    );

    hooks.detour(
        "Inventory::partner_bag",
        addresses.partner_bag,
        accessor::partner_bag_stub as unsafe extern "C" fn() as usize,
        &ACCESSOR_PROLOGUE,
    );

    // `sub esp, 8; push esi; mov esi, ecx`
    const DRAW_PROLOGUE: [u8; 6] = [0x83, 0xEC, 0x08, 0x56, 0x8B, 0xF1];

    panel::set_continue(addresses.draw_panels_continue);
    panel::set_draw(addresses.draw_panels);
    panel::set_widget_visibility(addresses.widget_set_visible);
    label::set_addresses(addresses.gui_text_factory, addresses.gui_text_vtable);
    hooks.detour(
        "Menu::draw_panels",
        addresses.draw_panels,
        panel::draw_stub as unsafe extern "C" fn() as usize,
        &DRAW_PROLOGUE,
    );

    // `mov eax, [esp+4]; cmp ...`
    const BAG_BY_ID_PROLOGUE: [u8; 5] = [0x8B, 0x44, 0x24, 0x04, 0x83];

    hooks.detour(
        "Inventory::bag_by_id",
        addresses.bag_by_id,
        accessor::character_bag_stub as unsafe extern "C" fn() as usize,
        &BAG_BY_ID_PROLOGUE,
    );

    hooks.detour(
        "Bag::count_empty",
        addresses.bag_count_empty,
        bag::count_empty_stub as unsafe extern "C" fn() as usize,
        &COUNT_EMPTY_PROLOGUE,
    );

    bag::set_callers(addresses);
    hooks.detour(
        "Bag::first_empty",
        addresses.bag_first_empty,
        bag::first_empty_stub as unsafe extern "C" fn() as usize,
        &FIRST_EMPTY_PROLOGUE,
    );

    // `sub esp, 8; push esi; push edi` - exactly the five bytes a jump needs,
    // with no instruction left half-overwritten.
    const FIND_ITEM_PROLOGUE: [u8; 5] = [0x83, 0xEC, 0x08, 0x56, 0x57];

    search::set_continue(addresses.bag_find_item_continue);
    search::set_slot_user(addresses.find_item_slot_user);
    hooks.detour(
        "Bag::find_item",
        addresses.bag_find_item,
        search::find_item_stub as unsafe extern "C" fn() as usize,
        &FIND_ITEM_PROLOGUE,
    );

    // `sub esp, 8; push ebp; push edi` - five bytes, three whole instructions.
    const CAN_STACK_PROLOGUE: [u8; 5] = [0x83, 0xEC, 0x08, 0x55, 0x57];

    stack::set_continue(addresses.bag_can_stack_continue);
    hooks.detour(
        "Bag::can_stack",
        addresses.bag_can_stack,
        stack::can_stack_stub as unsafe extern "C" fn() as usize,
        &CAN_STACK_PROLOGUE,
    );

    // `push ecx; push ebx; push esi; push edi; mov edi, ecx` - six bytes.
    const HAS_AMMO_PROLOGUE: [u8; 6] = [0x51, 0x53, 0x56, 0x57, 0x8B, 0xF9];

    reload::set_ammo_table(addresses.ammo_table);
    reload::set_has_ammo_continue(addresses.bag_has_ammo_continue);
    hooks.detour(
        "Bag::has_ammo",
        addresses.bag_has_ammo,
        reload::has_ammo_stub as unsafe extern "C" fn() as usize,
        &HAS_AMMO_PROLOGUE,
    );

    // `sub esp, 0x2C; push ebx; mov ebx, ecx` - six bytes.
    const LOAD_AMMO_PROLOGUE: [u8; 6] = [0x83, 0xEC, 0x2C, 0x53, 0x8B, 0xD9];

    reload::set_load_ammo_continue(addresses.bag_load_ammo_continue);
    hooks.detour(
        "Bag::load_ammo",
        addresses.bag_load_ammo,
        reload::load_ammo_stub as unsafe extern "C" fn() as usize,
        &LOAD_AMMO_PROLOGUE,
    );

    // `mov ecx, [0xDCBF44]` - one instruction of six bytes, which the
    // trampoline redoes from the address table.
    const COUNT_ITEM_PROLOGUE: [u8; 6] = [0x8B, 0x0D, 0x44, 0xBF, 0xDC, 0x00];

    tally::set_continue(addresses.count_item_continue);
    tally::set_owner_holder(addresses.bag_owner_holder);
    hooks.detour(
        "count_item",
        addresses.count_item,
        tally::count_item_stub as unsafe extern "C" fn() as usize,
        &COUNT_ITEM_PROLOGUE,
    );

    // `sub esp, 8; push ebx; push esi` - five bytes.
    const OWNER_COUNT_PROLOGUE: [u8; 5] = [0x83, 0xEC, 0x08, 0x53, 0x56];

    tally::set_owner_count_continue(addresses.owner_count_item_continue);
    hooks.detour(
        "owner_count_item",
        addresses.owner_count_item,
        tally::owner_count_stub as unsafe extern "C" fn() as usize,
        &OWNER_COUNT_PROLOGUE,
    );

    // Whatever was done to the six, they have to fit in them.
    tidy::set_continue(addresses.bag_organize_continue);
    hooks.detour(
        "Bag::organize",
        addresses.bag_organize,
        tidy::organize_stub as unsafe extern "C" fn() as usize,
        &tidy::PROLOGUE,
    );

    // The same first instruction as `count_item`: `mov ecx, [0xDCBF44]`.
    partner_equip::set_continue(addresses.partner_equip_handgun_continue);
    partner_equip::set_owner_holder(addresses.bag_owner_holder);
    hooks.detour(
        "partner_equip_handgun",
        addresses.partner_equip_handgun,
        partner_equip::equip_stub as unsafe extern "C" fn() as usize,
        &COUNT_ITEM_PROLOGUE,
    );

    // Runs every frame of play, and is written while there is no room to play
    // in yet: this is a few milliseconds after the code is decrypted.
    crate::game::play::set_addresses(addresses);
    frame::set_continue(addresses.room_phases_run_continue);
    let on_the_frame = hooks.detour(
        "RoomPhases::run",
        addresses.room_phases_run,
        frame::frame_stub as unsafe extern "C" fn() as usize,
        &frame::PROLOGUE,
    );
    if !on_the_frame {
        frame::not_installed();
    }

    // Confirming an item: the saved slot must be a head, never a filler.
    confirm::set_continue(addresses.menu_confirm_continue);
    detour::jump_over(
        &mut hooks.patches,
        "the confirmed-slot save",
        addresses.menu_confirm_save,
        &confirm::SAVE_SLOT,
        confirm::confirm_stub as unsafe extern "C" fn() as usize,
    );

    // On both sides of the keys: the selection must not be on a filler.
    step::set_continue(addresses.menu_read_phase_continue, addresses.menu_show_selection_continue);
    detour::jump_over(
        &mut hooks.patches,
        "the start of the item list's step",
        addresses.menu_read_phase,
        &step::READ_PHASE,
        step::start_stub as unsafe extern "C" fn() as usize,
    );
    detour::jump_over(
        &mut hooks.patches,
        "the end of the item list's step",
        addresses.menu_show_selection,
        &step::FIRST_TAB,
        step::end_stub as unsafe extern "C" fn() as usize,
    );

    // Moving down: from the right column the game could step out of the six.
    cursor::stay_among_the_six(&mut hooks.patches, &addresses.menu_step_down);

    // And from the bottom row there is more to show than the game knows of.
    edge::listen(&mut hooks.patches, &addresses.menu_no_row_below, addresses.menu_show_selection);

    log_info!("{} hook(s) installed.", hooks.len());
    hooks
}

/// Installs every hook and keeps the registry for the life of the process.
///
/// # Safety
/// See `install_all`.
pub unsafe fn install_and_keep(addresses: &Addresses) {
    let hooks = install_all(addresses);

    match INSTALLED.lock() {
        Ok(mut slot) => *slot = Some(hooks),
        Err(_) => log_warn!("Hook registry was poisoned; hooks stay installed but cannot be undone."),
    }
}

/// Removes every installed hook, putting the game's own code back.
///
/// Exposed so a running session can be compared with and without the mod's
/// changes without restarting the game, which is the fastest way to tell a
/// hook's effect from a coincidence.
///
/// # Safety
/// The game module must still be mapped, and no other code may have patched
/// over these addresses since.
pub unsafe fn remove_all_installed() {
    match INSTALLED.lock() {
        Ok(mut slot) => match slot.as_mut() {
            Some(hooks) => hooks.remove_all(),
            None => log_info!("No hooks are installed."),
        },
        Err(_) => log_warn!("Hook registry is poisoned; refusing to touch the game's code."),
    }
}
