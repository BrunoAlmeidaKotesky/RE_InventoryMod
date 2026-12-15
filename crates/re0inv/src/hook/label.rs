//! Text of our own on the game's screens, drawn by the game.
//!
//! The game's screens are trees of GUI objects. Every node starts with the
//! same base, set up by `0x00875420`: a priority at `+0x08`, flags at `+0x54`
//! (bit 0 is "drawn", as `0x00880D30` shows), the first child at `+0x60`, the
//! next sibling at `+0x64` (`0x00880D57` walks them), the parent at `+0x68`,
//! and two more pointers at `+0x6C` and `+0x70`.
//!
//! One kind of node is plain text, `cGUIObjText`. `0x0089AA70` makes one: it
//! takes `0x180` bytes from the GUI allocator and runs the constructor
//! `0x008964D0`, which sets the vtable `0xD26678` (the class name sits just
//! before it in the image), a colour at `+0xE4` and a size of 16 at `+0xE8`
//! and `+0xEC`. Slot 23 of that vtable, `0x00896940`, is "set the text":
//! `__thiscall(text, length, int)`, `ret 0xC`, which measures the string and
//! keeps its own copy.
//!
//! So a label is one of those nodes hung under a node of the screen. The tree
//! owns it from then on and frees it with the screen.
//!
//! That such nodes can be added to a live tree at all, and which fields have
//! to be filled for it to draw, was learned from ThirteenAG's Fusion Fix for
//! this game, which builds its settings pages this way. Nothing of its code
//! is used; every address and offset here was read from this build.
//!
//! Everything in this module runs on the game's thread.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::core::logging::{log_debug, log_info, log_warn};
use crate::debug::memory;
use crate::game::call::thiscall3;

/// Offsets every GUI node shares.
const PRIORITY: usize = 0x08;
const FLAGS: usize = 0x54;
const FIRST_CHILD: usize = 0x60;
const NEXT_SIBLING: usize = 0x64;
const PARENT: usize = 0x68;
const OWNER: usize = 0x6C;
const RESOURCE: usize = 0x70;
/// Where a node sits, as two floats.
const POSITION: usize = 0xA0;

/// Offsets of a text node.
const TEXT_COLOUR: usize = 0xE4;
const TEXT_SIZE: usize = 0xE8;
const TEXT_STATE: usize = 0x118;

const FLAG_DRAWN: u32 = 0x1;
const FLAG_ACTIVE: u32 = 0x8;
const FLAG_MOVED: u32 = 0x1_0000;
const FLAG_CHILDREN_CHANGED: u32 = 0x4_0000;
/// Copied onto a new node when the screen that owns it has bit `0x400` set
/// in the word at `+0x148`.
const FLAG_FROM_OWNER: u32 = 0x20_0000;
const OWNER_FLAGS: usize = 0x148;
const OWNER_FLAG_COPIED: u32 = 0x400;

/// Drawn over everything else under the same parent.
const PRIORITY_ON_TOP: u32 = 1000;

/// Slot of "set the text" in a text node's vtable.
const SLOT_SET_TEXT: usize = 23;

/// Where code and vtables can be: inside the game's image.
const IMAGE: std::ops::Range<usize> = 0x0040_0000..0x0100_0000;

static TEXT_FACTORY: AtomicUsize = AtomicUsize::new(0);
static TEXT_VTABLE: AtomicUsize = AtomicUsize::new(0);

pub fn set_addresses(text_factory: usize, text_vtable: usize) {
    TEXT_FACTORY.store(text_factory, Ordering::Relaxed);
    TEXT_VTABLE.store(text_vtable, Ordering::Relaxed);
}

fn pointer(address: usize) -> Option<usize> {
    memory::read_i32(address).map(|value| value as u32 as usize)
}

fn word(address: usize) -> Option<u32> {
    memory::read_i32(address).map(|value| value as u32)
}

/// Whether `node` reads as a GUI object: aligned, with a vtable in the image.
pub fn is_node(node: usize) -> bool {
    node != 0 && node.is_multiple_of(4) && pointer(node).is_some_and(|vtable| IMAGE.contains(&vtable))
}

/// The node a node hangs under, if it has one.
pub fn parent_of(node: usize) -> Option<usize> {
    pointer(node + PARENT).filter(|parent| is_node(*parent))
}

/// Where a node sits relative to its parent.
pub fn position_of(node: usize) -> Option<(f32, f32)> {
    let x = word(node + POSITION)?;
    let y = word(node + POSITION + 4)?;
    Some((f32::from_bits(x), f32::from_bits(y)))
}

/// One line describing a node, for the log.
pub fn describe(node: usize) -> String {
    let read = |offset: usize| word(node + offset).unwrap_or(0xDEAD_DEAD);
    let (x, y) = position_of(node).unwrap_or((f32::NAN, f32::NAN));

    format!(
        "0x{node:08X} vtable 0x{:08X} priority {} flags 0x{:08X} child 0x{:08X} next 0x{:08X} parent 0x{:08X} owner 0x{:08X} resource 0x{:08X} at ({x:.1}, {y:.1})",
        read(0),
        read(PRIORITY),
        read(FLAGS),
        read(FIRST_CHILD),
        read(NEXT_SIBLING),
        read(PARENT),
        read(OWNER),
        read(RESOURCE),
    )
}

/// Makes a text node and hangs it under `parent`, last among its children.
///
/// # Safety
/// `parent` must be a live node of a screen that is up, and this the game's
/// thread: the game's allocator and the tree are used without any lock.
pub unsafe fn add_text(parent: usize, text: &str, x: f32, y: f32, size: u32, colour: u32) -> Option<usize> {
    let factory = TEXT_FACTORY.load(Ordering::Relaxed);
    let vtable = TEXT_VTABLE.load(Ordering::Relaxed);
    if factory == 0 || vtable == 0 || !is_node(parent) {
        return None;
    }

    let owner = pointer(parent + OWNER).filter(|owner| *owner != 0)?;

    // Safety: `cdecl void*()`, the game's own factory for this class.
    let make: unsafe extern "C" fn() -> usize = unsafe { std::mem::transmute(factory) };
    let node = unsafe { make() };

    if node == 0 || pointer(node) != Some(vtable) {
        log_warn!("Label: the factory did not answer with a text node (0x{node:08X}).");
        return None;
    }

    let write = |offset: usize, value: u32| unsafe { ((node + offset) as *mut u32).write_volatile(value) };

    let mut last = None;
    let mut child = pointer(parent + FIRST_CHILD).filter(|child| is_node(*child));
    while let Some(current) = child {
        last = Some(current);
        child = pointer(current + NEXT_SIBLING).filter(|next| is_node(*next));
    }

    write(PRIORITY, PRIORITY_ON_TOP);
    write(PARENT, parent as u32);
    write(OWNER, owner as u32);
    // No resource of its own: the text uses the fonts every screen shares.
    write(RESOURCE, 0);
    let mut flags = word(node + FLAGS).unwrap_or(0) | FLAG_DRAWN | FLAG_ACTIVE;
    if word(owner + OWNER_FLAGS).is_some_and(|flags| flags & OWNER_FLAG_COPIED != 0) {
        flags |= FLAG_FROM_OWNER;
    }
    write(FLAGS, flags);

    match last {
        Some(last) => unsafe { ((last + NEXT_SIBLING) as *mut u32).write_volatile(node as u32) },
        None => unsafe { ((parent + FIRST_CHILD) as *mut u32).write_volatile(node as u32) },
    }
    unsafe {
        let flags = (parent + FLAGS) as *mut u32;
        flags.write_volatile(flags.read_volatile() | FLAG_CHILDREN_CHANGED);
    }

    unsafe {
        set_text(node, text);
        place(node, x, y, size, colour);
    }

    log_info!("Label \"{text}\" added: {}", describe(node));
    Some(node)
}

/// Changes what a text node says.
///
/// # Safety
/// `node` must be a live text node, on the game's thread.
pub unsafe fn set_text(node: usize, text: &str) {
    let Some(vtable) = pointer(node).filter(|vtable| IMAGE.contains(vtable)) else {
        return;
    };
    let Some(setter) = pointer(vtable + SLOT_SET_TEXT * 4).filter(|setter| IMAGE.contains(setter)) else {
        return;
    };

    // The renderer reads `<` and `>` as the start of a tag.
    let text: String = text
        .chars()
        .map(|c| match c {
            '<' => '(',
            '>' => ')',
            other => other,
        })
        .collect();

    // The routine checks its pointer for null and takes a length; a
    // terminator is kept anyway, for whatever reads the copy as a C string.
    let mut bytes = text.into_bytes();
    let length = bytes.len();
    bytes.push(0);

    // Safety: `__thiscall(text, length, int)`, `ret 0xC`; -1 is what the
    // game's own callers pass last.
    unsafe { thiscall3(setter, node, bytes.as_ptr() as usize, length, usize::MAX) };
}

/// Moves, sizes and colours a text node.
///
/// # Safety
/// `node` must be a live text node, on the game's thread.
pub unsafe fn place(node: usize, x: f32, y: f32, size: u32, colour: u32) {
    let write = |offset: usize, value: u32| unsafe { ((node + offset) as *mut u32).write_volatile(value) };

    write(POSITION, x.to_bits());
    write(POSITION + 4, y.to_bits());
    write(TEXT_COLOUR, colour);
    write(TEXT_SIZE, size);
    write(TEXT_SIZE + 4, size);
    write(TEXT_STATE, word(node + TEXT_STATE).unwrap_or(0) | FLAG_MOVED);
    write(FLAGS, word(node + FLAGS).unwrap_or(0) | FLAG_MOVED);
}

/// Shows or hides a text node.
///
/// # Safety
/// `node` must be a live text node, on the game's thread.
pub unsafe fn show(node: usize, visible: bool) {
    let Some(flags) = word(node + FLAGS) else { return };
    let shown = if visible { FLAG_DRAWN | FLAG_ACTIVE } else { 0 };
    let next = (flags & !FLAG_DRAWN) | shown;

    if next != flags {
        unsafe { ((node + FLAGS) as *mut u32).write_volatile(next) };
        log_debug!("Label 0x{node:08X} {}.", if visible { "shown" } else { "hidden" });
    }
}
