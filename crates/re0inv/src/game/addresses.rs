//! Where the functions we care about live, per build.
//!
//! Every address here was read out of this build's own disassembly and is
//! recorded in `docs/game-internals.md` with the evidence. Addresses from any
//! other source are hypotheses until they are checked the same way.
//!
//! Nothing is patched unless the build matches exactly. Writing a jump into the
//! middle of whatever happens to sit at an address in some other build is how a
//! mod corrupts a save.

use super::build::Build;

/// Addresses for one game build. All are runtime virtual addresses; the module
/// has no ASLR and always loads at its preferred base.
///
/// The table is complete in every build; a single-feature build simply reads
/// fewer of the fields, which is what the allow below is about.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(all(feature = "expanded", feature = "itembox", feature = "doors", feature = "saveanywhere")),
    allow(dead_code)
)]
pub struct Addresses {
    /// `int __thiscall(Bag*)` - number of empty slots.
    pub bag_count_empty: usize,
    /// `int __thiscall(Bag*)` - index of the first empty slot, or -1 if full.
    pub bag_first_empty: usize,
    /// Return addresses of the calls to `bag_first_empty` made for a two-slot
    /// item: in `Bag::add_item` (`call` at `0x004DB568`) and in its slot-finding
    /// helper `0x004DAFB0` (`call` at `0x004DB092`). Both follow `cmp eax, 2` on
    /// the item's width. A two-slot item is placed differently from a single,
    /// and the return address is what tells the two requests apart.
    pub two_slot_first_empty_callers: [usize; 2],
    /// Return address of the call to `bag_first_empty` made for a single item,
    /// in the slot-finding helper `0x004DAFB0` (`call` at `0x004DB0BC`). The
    /// window may be moved for this caller, as for the two above; every other
    /// caller keeps its window where it is.
    pub single_first_empty_caller: usize,
    /// Return addresses of the calls to `bag_count_empty` made for a two-slot
    /// item: `Bag::add_item` (`call` at `0x004DB55C`) and the helper (`call` at
    /// `0x004DB086`), each followed by `cmp eax, 2`. Only these may have the
    /// store packed to make the pair fit.
    pub two_slot_count_empty_callers: [usize; 2],
    /// Return addresses of the other two calls to `bag_count_empty`, both in
    /// the exchange handler: `call` at `0x005E41F7` for the bag of whoever is
    /// played, then at `0x005E4204` for the partner's. At both, `ebx` and
    /// `esi` still hold the ids of the items chosen on the two sides, in that
    /// order (`0x005E4053`, `0x005E405E`).
    pub exchange_count_empty_callers: [usize; 2],
    /// `mov [edi+0x2B8], eax` in the menu state machine: confirming an item
    /// saves the cursor for the action submenu. Six bytes, replaced whole.
    pub menu_confirm_save: usize,
    /// The instruction after it.
    pub menu_confirm_continue: usize,
    /// `mov eax, [edi+0x294]` in the item list's routine: the phase is read
    /// here every frame, once the keys are known and before any of them acts.
    pub menu_read_phase: usize,
    /// The instruction after it.
    pub menu_read_phase_continue: usize,
    /// `lea esi, [edi+0x3F4]` in the same routine: the keys have acted, and
    /// from here on the panel is made to show it.
    pub menu_show_selection: usize,
    /// The instruction after it.
    pub menu_show_selection_continue: usize,
    /// The `jge` that ends a step down from the bottom row, leading to
    /// `menu_show_selection`, once for each of the three selections below.
    pub menu_no_row_below: [usize; 3],
    /// `cmp eax, 1` near the end of a step down, once for each selection the
    /// screen keeps: the list's, the second item's of a Combine, and the one
    /// in the partner's half. `eax` is how many slots the item there takes.
    pub menu_step_down: [usize; 3],
    /// `int __thiscall(Bag*, int id)` - slot holding an item, or -1.
    ///
    /// Every question the game asks about what the player is carrying comes
    /// through here. The two narrower searches it dispatches to have no other
    /// caller, so this is the only place an item can be missed.
    pub bag_find_item: usize,
    /// The fourth instruction of that function, where its prologue ends.
    pub bag_find_item_continue: usize,
    /// Where the call in the routine that takes an item away (`0x004DB910`)
    /// returns to. Outside the screen it is the only one of the ten callers
    /// that goes on to use the slot: the others compare the answer with -1.
    pub find_item_slot_user: usize,
    /// `bool __thiscall(Bag*, int id, int amount)` - whether the piles of
    /// that item among the six slots have room for the whole amount. Asked
    /// only by the slot-finding helper `0x004DAFB0` (`call` at `0x004DB0A4`),
    /// which answers "merge" on a yes; `Bag::add_item` then pours the amount
    /// in with `0x004DC070`. Its callees `0x004DD470` and `0x004DC880` are
    /// table lookups that call nothing.
    pub bag_can_stack: usize,
    /// The fourth instruction of that function: `mov edi, ecx`.
    pub bag_can_stack_continue: usize,
    /// `bool __thiscall(Bag*)` - whether the six slots hold ammunition for the
    /// equipped weapon. Starts `push ecx; push ebx; push esi; push edi;
    /// mov edi, ecx`, six bytes. Called from the player's code at
    /// `0x004EFFA9`, `0x004F75E2`, `0x004F7EAB` and `0x004F8597`.
    pub bag_has_ammo: usize,
    /// The instruction after those five.
    pub bag_has_ammo_continue: usize,
    /// `bool __thiscall(Bag*)` - reloads the equipped weapon from the six slots:
    /// gathers the piles of its ammunition, fills it to what `0x004DC880`
    /// says it holds, clears emptied slots and runs `organize`. Starts
    /// `sub esp, 0x2C; push ebx; mov ebx, ecx`, six bytes. One caller,
    /// `0x0050595C`.
    pub bag_load_ammo: usize,
    /// The instruction after those three.
    pub bag_load_ammo_continue: usize,
    /// `void __thiscall(Bag*, int moved_to[6])` - tidies the six slots: clears
    /// fillers and what is used up, lays the two-slot items first and the
    /// single ones after them, and answers where each slot went, or -1. Asserts
    /// that all of it fits. Starts `sub esp, 0x3C; push ebx; mov ebx,
    /// [esp+0x44]`, eight bytes. Fifteen callers, each right after changing
    /// something in a bag.
    pub bag_organize: usize,
    /// The instruction after those three: `push ebp`.
    pub bag_organize_continue: usize,
    /// `int __stdcall(character_id, item_id)` - the total count of an item in
    /// a character's six slots, or zero outright when the character's word at
    /// `+0x1030` is not positive. Starts `mov ecx, [0xDCBF44]`, six bytes.
    /// Called at `0x005AF9E4` (character 2, item `0x5B`) and `0x005AF9F5`
    /// (character 5, item `0x5A`).
    pub count_item: usize,
    /// The instruction after that one.
    pub count_item_continue: usize,
    /// `int __thiscall(owner, character_id, item_id)` - the same count taken
    /// from `owner+0x20` or `+0x60` directly. Starts `sub esp, 8; push ebx;
    /// push esi`, five bytes. Called from `0x004DD860` (which adds the blue
    /// charms of character 5 and the green of character 2, and is compared
    /// with 100 at `0x00403936`), and at `0x004039BD` and `0x004039ED`.
    pub owner_count_item: usize,
    /// The instruction after those three.
    pub owner_count_item_continue: usize,
    /// `void()` - equips the partner with a handgun from their six slots:
    /// item 3 if one is there, else item 4. Case 13 of the dispatcher at
    /// `0x00583260`. Starts `mov ecx, [0xDCBF44]`, six bytes.
    pub partner_equip_handgun: usize,
    /// The instruction after that one.
    pub partner_equip_handgun_continue: usize,
    /// Global holding the object the two bags live in, at `+0x20` and `+0x60`:
    /// what the game loads into `ecx` before calling the by-id accessor.
    pub bag_owner_holder: usize,
    /// Table of dwords indexed by item id: zero for an item that takes no
    /// ammunition, otherwise the ammunition's item id less `0x1F`
    /// (`mov ebx, [eax*4+0xCC6918]; add ebx, 0x1F` at `0x004DB200`).
    pub ammo_table: usize,

    /// `Bag* __thiscall(owner)` - the played character's bag. Called by the
    /// panel drawing code every frame, which makes it the one that matters.
    pub player_bag: usize,
    /// `Bag* __thiscall(owner)` - the partner's bag.
    pub partner_bag: usize,
    /// `Bag* __thiscall(owner, character_id)` - the primitive the rest of the
    /// game reaches for, and what the wrapper at 0x0050DC70 calls.
    pub bag_by_id: usize,

    /// Global holding the object that knows who the characters are.
    pub character_holder: usize,
    /// `__thiscall(holder)` - the character being played.
    pub played_character: usize,
    /// `__thiscall(holder)` - the other character.
    pub partner_character: usize,
    /// `__thiscall(character)` - that character's id.
    pub character_id: usize,

    /// `__thiscall(menu)` - draws both inventory panels. Three instructions,
    /// six bytes, before it touches anything.
    pub draw_panels: usize,
    /// The instruction after those three.
    pub draw_panels_continue: usize,
    /// `void __thiscall(widget, bool)` - shows or hides one widget of a screen:
    /// sets or clears bit 0 of `[widget+0x54]`. Starts `push esi; mov esi, ecx;
    /// mov cl, [esp+8]`. The inventory screen calls it at `0x005E783B` and
    /// around, on the widgets it keeps from `+0x408` to `+0x458`.
    pub widget_set_visible: usize,
    /// `void* __cdecl()` - makes a `cGUIObjText`: `0x180` bytes from the GUI
    /// allocator, then the constructor `0x008964D0`.
    pub gui_text_factory: usize,
    /// The vtable that constructor sets. Slot 23 is "set the text".
    pub gui_text_vtable: usize,

    // --- Door transition, all inside sDoorLoad::update at 0x00552300 ---

    /// The computation that sets the animation timer, 14 bytes.
    pub door_duration: usize,
    /// What is left of that computation afterwards, 28 bytes.
    pub door_duration_tail: usize,
    /// The branch used when the door has no model, `mov [edi+0x2C], 1.0f`.
    pub door_duration_modelless: usize,
    /// The re-arm that puts a second back when the room change is not done.
    pub door_duration_rearm: usize,
    /// State five's `je`, taken for as long as the door's motion is playing.
    pub door_motion_wait: usize,

    /// The routine that runs while the player is at a typewriter. Three
    /// instructions, five bytes, before it touches anything.
    pub typewriter: usize,
    /// The instruction after those three.
    pub typewriter_continue: usize,

    // --- The typewriter prompt, all inside that routine ---

    /// `mov [edi+0x10], 2.0f` at the end of the branch taken with an ink
    /// ribbon. The field is the sub-state the next frame dispatches on, and
    /// only `2.0f` reaches the code that reads which choice was made.
    pub typewriter_has_ribbon: usize,
    /// `mov [edi+0x10], 0.0f`, the same at the end of the branch without one.
    /// This is why that prompt never asks anything: the sub-state it leaves
    /// behind does not reach the choice.
    pub typewriter_no_ribbon: usize,
    /// `cmp dword ptr [esp+0x60], 1` - the choice the player made, where 1 is
    /// the first option. Five bytes.
    pub typewriter_choice: usize,
    /// `call set_room_phase` on the path taken after answering yes, with the
    /// phase already pushed. Five bytes.
    pub typewriter_open_screen: usize,

    // --- The inventory screen ---

    /// `call play_menu_animation` as the screen opens. Five bytes, with the
    /// animation's id already on the stack; id 1 brings the partner half in.
    pub inventory_open_animation: usize,
    /// `__thiscall(menu, animation)` - what that call goes to.
    pub play_menu_animation: usize,
    /// `inc dword ptr [edi+0x294]` where the screen finishes setting itself up.
    /// Six bytes, with the menu in `edi`.
    pub inventory_menu_start: usize,
    /// `cmp byte ptr [edi+0x2CA], 1` on the path taken when the played
    /// character changes. Seven bytes, and the `jne` after it reads its flags.
    pub inventory_change_character: usize,
    /// `mov eax, [esi+0x60]; push 0` as the screen closes. Five bytes.
    pub inventory_menu_close: usize,

    /// `cmp byte ptr [eax+0x25], 1; je <kick>` at the top of the handler that
    /// runs every frame while the selection is in the partner's half. Ten
    /// bytes. The byte tracks whether the partner is still there to exchange
    /// with, and the `je` throws the selection back out when they are not.
    pub partner_half_valid: usize,
    /// The instruction after that pair.
    pub partner_half_continue: usize,
    /// Where the `je` went: the write that puts the menu back in phase six.
    pub partner_half_kick: usize,

    /// `call <room getter>` in the exchange handler, with the partner
    /// character in `ecx`. Five bytes. Starts the check that keeps items 102
    /// and 127 apart in room 164, and it reads the partner without testing
    /// for null: `0x005DC9C0` answers zero while no partner is in the party,
    /// and the screen's own open path tests that, but this does not.
    pub exchange_partner_check: usize,
    /// `mov eax, [ecx+0xFF4]; ret` - what that call goes to.
    pub exchange_partner_room: usize,
    /// The first instruction past the whole check, where both item ids are
    /// still in `ebx` and `esi` and nothing is pending on the stack.
    pub exchange_partner_skip: usize,
    /// `test ebx, 0x80080`, six bytes: "left" in the browsing handler. What
    /// follows either wraps inside the six (`0x005E2185`, when the screen's
    /// mode is 3) or steps from the left column onto the personal item
    /// (`0x005E2224`).
    pub menu_browse_left: usize,
    /// The exchange command's handler, reached through the submenu's table at
    /// `0x005E57D8` (entry 5): checks `+0x28B`, shows the partner half, zeroes
    /// `+0x2BC` and sets phase 7.
    pub menu_enter_exchange: usize,
    /// `mov dword ptr [edi+0x294], 6`, ten bytes: back to the submenu, from
    /// the partner half (`0x005E3BA2`, `0x005E3BB3`) and from choosing a
    /// second item (`0x005E4BE8`, `0x005E4BF9`).
    pub menu_exchange_cancel: usize,
    /// `void __thiscall(menu)` - called by the game before it sets phase 2
    /// after an exchange (`0x005E4440`) and when a submenu is cancelled.
    pub menu_leave_exchange: usize,
    /// `test ebx, 0x20020`, six bytes: "right" in the partner half's handler.
    pub menu_exchange_right: usize,

    // --- Saving and loading ---

    /// `imul edi, 0x1C850` where the game works out which slot it is saving to.
    /// Six bytes, with the slot index in `edi`.
    pub save_slot: usize,
    /// `imul esi, 0x1C850`, the same on the load path, with the slot in `esi`.
    pub load_slot: usize,
    /// The first `call` of the routine that starts a new game. Five bytes.
    pub new_game: usize,

    /// `__thiscall(manager, phase)` - puts the game into a screen. Phase 5 is
    /// the inventory and 6 is saving.
    pub set_room_phase: usize,
    /// Global holding the room manager, the object `set_room_phase` is
    /// called on (`mov ecx, [0xDCBEB4]` in the accessor at `0x00402500`). Its
    /// phase stack is at `+0xB8`: `+0x14` the current phase, `+0x18` the one
    /// asked for or `-1`. Phase 1 is the game in play (`cmp eax, 1` at
    /// `0x0054F7C0`, after the getter `0x0060D780`).
    pub room_manager: usize,
    /// Global holding the object whose byte at `+0x28` labels a save. Both
    /// places that open the save screen write it first: the typewriter at
    /// `0x0057AE1B` and the end-of-game save at `0x0057F519`.
    pub save_label_holder: usize,
    /// The five globals the message routine `0x0054F620` consults, in its
    /// order (`0x0054F7C9` to `0x0054F89F`), before it puts a prompt on
    /// screen. Each holds an object or null; what each object is has not
    /// been named. The fields read are listed in `game::play`.
    pub prompt_guards: [usize; 5],
    /// `void __thiscall(phases)` - runs the room manager's phases for one
    /// frame: applies the one asked for, then calls the current one. Reached
    /// every frame of play by a tail jump at `0x00610C4D` from the room
    /// manager's own per-frame routine (`0x00610BB0`), whatever the party.
    /// Starts `push esi; mov esi, ecx; mov eax, [esi+0x18]`.
    pub room_phases_run: usize,
    /// The instruction after those three, where a trampoline rejoins it.
    pub room_phases_run_continue: usize,
    /// Global holding the table of everything placed in the world, 1256
    /// entries of `0x5C` bytes from `+0x28`. See `game::world`.
    pub object_table_holder: usize,
    /// Global holding the story flags, bits from `+0x20` (`0x0059B8D0` reads
    /// one, `0x0059BD50` sets one).
    pub story_flags_holder: usize,
    /// Global holding what is being played, the story or Leech Hunter, at
    /// `+0x5C` (`0x00A885B0` answers `ecx+0x50`, and its callers compare
    /// `[eax+0xC]` with 1).
    pub game_data_holder: usize,
    /// `bool __thiscall(inventory)` - readies the inventory screen. Called
    /// before the phase is set, and answers whether it may be opened at all.
    pub prepare_inventory: usize,
    /// Global holding the object `prepare_inventory` is called on.
    pub inventory_holder: usize,

    /// The three `push <format>` sites that build the path of a message
    /// archive. The language name is already on the stack at each of them.
    pub message_language: [usize; 3],
    /// The format string those three push, which the trampolines push again.
    pub message_format: usize,

    /// `__thiscall(transition)` - the per-frame update of the door transition.
    /// Three instructions, twelve bytes, before it touches anything.
    pub door_update: usize,
    /// The instruction after those three.
    pub door_update_continue: usize,

    /// The four fade durations, each the immediate of a `mov [esp], imm32`.
    pub door_fade_screen_out: usize,
    pub door_fade_audio_out: usize,
    pub door_fade_in: usize,
    pub door_fade_final: usize,

}

/// `MasterRelease Jan 28 2025 16:45:59`.
const JAN_2025: Addresses = Addresses {
    bag_count_empty: 0x004D_B480,
    bag_first_empty: 0x004D_B440,
    two_slot_first_empty_callers: [0x004D_B56D, 0x004D_B097],
    single_first_empty_caller: 0x004D_B0C1,
    two_slot_count_empty_callers: [0x004D_B561, 0x004D_B08B],
    exchange_count_empty_callers: [0x005E_41FC, 0x005E_4209],
    menu_confirm_save: 0x005E_382B,
    menu_confirm_continue: 0x005E_3831,
    menu_read_phase: 0x005E_1E8E,
    menu_read_phase_continue: 0x005E_1E94,
    menu_show_selection: 0x005E_510E,
    menu_show_selection_continue: 0x005E_5114,
    menu_no_row_below: [0x005E_20E2, 0x005E_4CD5, 0x005E_3CA5],
    menu_step_down: [0x005E_213C, 0x005E_4D2F, 0x005E_3D2D],
    bag_find_item: 0x004D_B130,
    bag_find_item_continue: 0x004D_B135,
    find_item_slot_user: 0x004D_B958,
    bag_can_stack: 0x004D_BC70,
    bag_can_stack_continue: 0x004D_BC75,
    bag_has_ammo: 0x004D_B1D0,
    bag_has_ammo_continue: 0x004D_B1D6,
    bag_load_ammo: 0x004D_B6B0,
    bag_load_ammo_continue: 0x004D_B6B6,
    bag_organize: 0x004D_A9D0,
    bag_organize_continue: 0x004D_A9D8,
    count_item: 0x005A_F2C0,
    count_item_continue: 0x005A_F2C6,
    owner_count_item: 0x004D_D6A0,
    owner_count_item_continue: 0x004D_D6A5,
    partner_equip_handgun: 0x0057_F5A0,
    partner_equip_handgun_continue: 0x0057_F5A6,
    bag_owner_holder: 0x00DC_BF44,
    ammo_table: 0x00CC_6918,

    player_bag: 0x004D_C8E0,
    partner_bag: 0x004D_CA00,
    bag_by_id: 0x004D_C8B0,

    character_holder: 0x00DC_BF3C,
    played_character: 0x004E_C780,
    partner_character: 0x0096_CD30,
    character_id: 0x0052_2AF0,

    draw_panels: 0x005E_7240,
    draw_panels_continue: 0x005E_7246,
    widget_set_visible: 0x0088_0D30,
    gui_text_factory: 0x0089_AA70,
    gui_text_vtable: 0x00D2_6678,

    door_duration: 0x0055_2A13,
    door_duration_tail: 0x0055_2A21,
    door_duration_modelless: 0x0055_2A46,
    door_duration_rearm: 0x0055_255C,
    door_motion_wait: 0x0055_2630,

    typewriter: 0x0057_A9D0,
    typewriter_continue: 0x0057_A9D5,

    typewriter_has_ribbon: 0x0057_AD69,
    typewriter_no_ribbon: 0x0057_ADA4,
    typewriter_choice: 0x0057_ADF7,
    typewriter_open_screen: 0x0057_AE36,

    inventory_open_animation: 0x005E_1EBF,
    play_menu_animation: 0x005D_C170,
    inventory_menu_start: 0x005E_1EF6,
    inventory_change_character: 0x005E_2F3A,
    inventory_menu_close: 0x005D_8D03,

    partner_half_valid: 0x005E_3B9E,
    partner_half_continue: 0x005E_3BA8,
    partner_half_kick: 0x005E_50F7,
    exchange_partner_check: 0x005E_40E3,
    exchange_partner_room: 0x0052_6490,
    exchange_partner_skip: 0x005E_41AD,
    menu_browse_left: 0x005E_2158,
    menu_enter_exchange: 0x005E_3A48,
    menu_exchange_cancel: 0x005E_50F7,
    menu_leave_exchange: 0x005D_C270,
    menu_exchange_right: 0x005E_3E1A,

    save_slot: 0x0061_36D9,
    load_slot: 0x0061_27E1,
    new_game: 0x0041_240C,

    set_room_phase: 0x0061_0E00,
    room_manager: 0x00DC_BEB4,
    save_label_holder: 0x00DC_C018,
    prompt_guards: [0x00DC_BEB0, 0x00DC_BEB8, 0x00DC_BEA0, 0x00DC_BEBC, 0x00DC_BEA4],
    room_phases_run: 0x0060_A230,
    room_phases_run_continue: 0x0060_A236,
    object_table_holder: 0x00DC_C010,
    story_flags_holder: 0x00DC_C014,
    game_data_holder: 0x00DC_BE9C,
    prepare_inventory: 0x005D_7550,
    inventory_holder: 0x00DC_EBD0,

    message_language: [0x0040_847E, 0x005D_67F1, 0x005D_6B61],
    message_format: 0x00CB_5DDC,

    door_update: 0x0055_2300,
    door_update_continue: 0x0055_230C,

    door_fade_screen_out: 0x0055_236D,
    door_fade_audio_out: 0x0055_2380,
    door_fade_in: 0x0055_24BC,
    door_fade_final: 0x0055_25AB,

};

pub fn for_build(build: &Build) -> Option<Addresses> {
    build.is_supported().then_some(JAN_2025)
}
