#![doc = include_str!("../README.md")]

pub use serde_json::Value;

/// Version returned by the guest's `mod_abi` export.
pub const ABI: i32 = 1;

/// First argument of the guest's `mod_call` export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Call {
    /// Start from settings and any state kept by an earlier instance.
    Begin = 0,
    /// Read changes and ask for actions at the start of the tick.
    Tick = 1,
    /// Answer a question from the game.
    Answer = 2,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_numbers_of_the_first_abi() {
        assert_eq!(ABI, 1);
        assert_eq!([Call::Begin, Call::Tick, Call::Answer].map(|call| call as i32), [0, 1, 2]);
    }
}
