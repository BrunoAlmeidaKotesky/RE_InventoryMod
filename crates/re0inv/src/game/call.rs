//! Calling the game's own functions.
//!
//! Some of what the mod replaces needs answers only the game can give: which
//! character is being played, which one is the partner. Reimplementing those
//! would mean reimplementing everything they touch, so they are called instead.
//!
//! The game is C++ built with MSVC, so its methods are `__thiscall`, which Rust
//! cannot declare on stable. Each helper here is a naked stub that puts the
//! arguments where the game expects them.

/// Calls a `__thiscall` method that takes no arguments beyond `this`.
///
/// The stub jumps rather than calls: the game's method returns straight to
/// whoever called this helper. That is correct because the helper itself is
/// cdecl, so its caller removes the arguments either way, and it saves a stack
/// frame in code that runs on every draw.
///
/// # Safety
/// `function` must be the entry point of a `__thiscall` method taking no stack
/// arguments, and `this` must be the object it expects.
#[unsafe(naked)]
pub unsafe extern "C" fn thiscall0(function: usize, this: usize) -> usize {
    core::arch::naked_asm!(
        "mov eax, [esp + 4]",
        "mov ecx, [esp + 8]",
        "jmp eax",
    )
}

/// Calls a `__thiscall` method that takes one stack argument.
///
/// A call rather than a jump this time: the method removes its own argument
/// on return, which leaves the stack exactly as this helper found it, and
/// the helper then returns to its cdecl caller in the ordinary way.
///
/// # Safety
/// `function` must be the entry point of a `__thiscall` method taking exactly
/// one four-byte stack argument, and `this` must be the object it expects.
#[unsafe(naked)]
pub unsafe extern "C" fn thiscall1(function: usize, this: usize, argument: usize) -> usize {
    core::arch::naked_asm!(
        "mov eax, [esp + 4]",
        "mov ecx, [esp + 8]",
        "push dword ptr [esp + 12]",
        "call eax",
        "ret",
    )
}

/// Calls a `__thiscall` method that takes three stack arguments.
///
/// As `thiscall1`: the method removes its own arguments on return.
///
/// # Safety
/// `function` must be the entry point of a `__thiscall` method taking exactly
/// three four-byte stack arguments, and `this` must be the object it expects.
#[unsafe(naked)]
pub unsafe extern "C" fn thiscall3(function: usize, this: usize, first: usize, second: usize, third: usize) -> usize {
    core::arch::naked_asm!(
        "mov eax, [esp + 4]",
        "mov ecx, [esp + 8]",
        // Pushed last to first. Each push moves the rest four bytes further
        // away, so the same offset reads the third, the second, the first.
        "push dword ptr [esp + 20]",
        "push dword ptr [esp + 20]",
        "push dword ptr [esp + 20]",
        "call eax",
        "ret",
    )
}
