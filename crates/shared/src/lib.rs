//! The whole engine as one shared library, so that an edit of a game links only the game.
//!
//! Rust gives no promise about how the types of two builds lie in memory, so a program with the library of another build
//! can go on with wrong numbers. Both hold a number that no two compilations share, and [`same`] compares them before
//! anything else runs.
#[cfg(target_os = "macos")]
use agentengine_game as _;

/// The program takes this over while it is compiled. Cargo compiles this crate again for each change of the engine, its
/// features, the profile, the flags or the compiler, and the macro gives another number each time.
const STAMP: u128 = agentengine_reflect_derive::nonce!();

/// The same number in a section of its own, where `agentengine` reads it without starting the library.
#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__TEXT,__agentengine")]
#[allow(unsafe_code, reason = "no other section has this name")]
static OWN: [u8; 16] = STAMP.to_le_bytes();

/// What the library itself says while the program runs. The name is the same in every build. Otherwise a library with
/// other features would not have it, and the call would go to address zero instead of telling what is wrong.
#[unsafe(no_mangle)]
#[inline(never)]
#[allow(unsafe_code, reason = "no other function has this name")]
extern "C" fn agentengine_shared_stamp() -> u128 {
    STAMP
}

/// End the program unless it was built with this library. It has to stay the first of the engine that a game calls.
///
/// macOS looks for some names before `main`. If the library has other features and lacks one, the program ends there with
/// the message of macOS, and never comes here.
///
/// It is always compiled into the program. A copy inside of the library would only compare the library with itself.
#[inline(always)]
#[allow(unsafe_code, reason = "no instruction of it runs")]
pub fn same() {
    // The number for the file of the program, as `OWN` for that of the library. A static would only be in the library.
    #[cfg(target_os = "macos")]
    unsafe {
        std::arch::asm!(
            ".pushsection __TEXT,__agentengine,regular,no_dead_strip",
            ".quad {}, {}",
            ".popsection",
            const STAMP as u64,
            const (STAMP >> 64) as u64,
            options(nomem, nostack, preserves_flags),
        );
    }
    if agentengine_shared_stamp() != STAMP {
        eprintln!(
            "error: this program was built with another engine than the libagentengine_shared.dylib that it has found\n  \
             fix: build both again, with `agentengine run` or `cargo run`"
        );
        std::process::exit(1);
    }
}
