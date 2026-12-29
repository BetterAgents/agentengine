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
/// It is always compiled into the program. A copy inside of the library would only compare the library with itself.
#[inline(always)]
pub fn same() {
    if agentengine_shared_stamp() != STAMP {
        eprintln!(
            "error: this program was built with another engine than the libagentengine_shared.dylib that it has found\n  \
             fix: build both again, with `agentengine run` or `cargo run`"
        );
        std::process::exit(1);
    }
}
