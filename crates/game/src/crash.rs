//! What stays when a game panics: where it was, a recording that leads there, and the state before.
use agentengine_core::{Fault, jobs};
use std::panic::Location;
use std::sync::Once;

/// The hash of a tick that never finished. A recording that ends with it was left by a panic.
pub const UNFINISHED: u64 = u64::from_le_bytes(*b"no end\0\0");

/// The file of a place in the code. The compiler of Windows names it with backslashes.
pub fn file(at: &Location<'_>) -> String {
    at.file().replace('\\', "/")
}

/// Run a part of the game. A panic becomes a fault with its place, also one on a thread that helps with a step of the
/// physics.
pub fn guard<T>(work: impl FnOnce() -> T) -> Result<T, Fault> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !jobs::watching() {
                return usual(info);
            }
            let payload = info.payload();
            let text = payload.downcast_ref::<&str>().map(|s| (*s).to_owned());
            let text = text.or_else(|| payload.downcast_ref::<String>().cloned());
            let fault =
                Fault::new(format!("the game panicked: {}", text.unwrap_or_else(|| "without a message".into())));
            let place = info.location().map_or((String::new(), 0), |l| (file(l), l.line()));
            jobs::tell(fault.at(place.0, place.1));
            // The backtrace, for those who ask for one with RUST_BACKTRACE.
            if std::env::var_os("RUST_BACKTRACE").is_some_and(|v| v != "0") {
                usual(info);
            }
        }));
    });
    jobs::watched(work).map_err(|told| told.unwrap_or_else(|| Fault::new("the game panicked")))
}

#[test]
fn a_panic_becomes_a_fault_with_its_place() {
    assert_eq!(guard(|| 3).unwrap(), 3);
    let nothing: Vec<u8> = Vec::new();
    let fault = guard(|| nothing[2]).unwrap_err();
    assert!(fault.cause.contains("index is 2") && fault.file.ends_with("crash.rs") && fault.line > 0, "{fault}");
    // The threads for large steps, and the one that helps a worker of Rayon.
    let line = line!() + 1;
    let fail = || -> () { panic!("somewhere {}", 7) };
    let helped = jobs::map(&[()], |_| guard(|| jobs::alone(fail)).unwrap_err());
    for fault in [guard(|| jobs::together(fail)).unwrap_err(), helped[0].clone()] {
        assert_eq!((&*fault.cause, fault.line), ("the game panicked: somewhere 7", line));
        assert!(fault.file.ends_with("crash.rs"), "{fault}");
    }
}
