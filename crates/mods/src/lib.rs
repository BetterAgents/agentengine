#![doc = include_str!("../README.md")]

use agentengine_core::{Fault, Result};
pub use agentengine_mod::{ABI, Call, Value};
// Keep both runtime builds checked while the adapters are being written.
use wasmi as _;
#[cfg(feature = "mods-fast")]
use wasmtime as _;

/// A runtime that opens a guest module with explicit limits.
pub trait Sandbox {
    /// Validate the module and allocate a fresh instance.
    fn open(&self, wasm: &[u8], limits: Limits) -> Result<Box<dyn Instance>>;
}

/// One running mod. The game keeps only its returned values across a save.
pub trait Instance {
    /// Pass a packed value to the guest and collect its answer.
    fn call(&mut self, what: Call, bytes: &[u8]) -> Result<Vec<u8>, Trap>;
    /// Work charged for the most recent call.
    fn spent(&self) -> Spent;
}

/// A failed guest call. Discard any actions from that call.
pub type Trap = Fault;

/// Cost of a guest call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    /// Bytes of guest memory.
    pub memory: usize,
    /// Units of execution used.
    pub fuel: u64,
}

/// Upper bounds for one guest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Memory in bytes.
    pub memory: usize,
    /// Units of execution per tick.
    pub fuel: u64,
    /// Largest answer in bytes.
    pub answer: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { memory: 16 * 1024 * 1024, fuel: 2_000_000, answer: 256 * 1024 }
    }
}

/// A request that the game checks against the mod's permissions.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Send a command to the game.
    Send(Value),
    /// Change a reflected value.
    Write { path: String, value: Value },
    /// Add an instance of a prefab.
    Spawn { prefab: String, name: String, at: Value },
    /// Remove a named entity.
    Remove { entity: String },
    /// Play a sound at a point or everywhere.
    Play { sound: String, at: Option<Value> },
    /// Tell the game a message.
    Tell(String),
}

/// An answer recorded in the order in which the game asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// Hash of the question and its position in the tick.
    pub asked: u64,
    /// Final value after all mods have answered.
    pub value: Value,
}

/// Everything a tick needs to play again without the mods.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Did {
    /// The mod number and each action in execution order.
    pub acts: Vec<(u8, Act)>,
    /// Answers in the order the game asked.
    pub answers: Vec<Answer>,
    /// State handed back by each mod to keep across saves.
    pub keeps: Vec<(u8, Vec<u8>)>,
}

/// Interpreter for guest modules.
pub struct Wasmi;

impl Sandbox for Wasmi {
    fn open(&self, _wasm: &[u8], _limits: Limits) -> Result<Box<dyn Instance>> {
        Err(Fault::new("the mod sandbox is not built yet").fix("leave mod code off in this build"))
    }
}

/// Compiling runtime for guest modules.
#[cfg(feature = "mods-fast")]
pub struct Wasmtime;

#[cfg(feature = "mods-fast")]
impl Sandbox for Wasmtime {
    fn open(&self, _wasm: &[u8], _limits: Limits) -> Result<Box<dyn Instance>> {
        Err(Fault::new("the mod sandbox is not built yet").fix("leave mod code off in this build"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unavailable_runtime_refuses_modules() {
        fn check(sandbox: &dyn Sandbox) {
            let result = sandbox.open(&[], Limits::default());
            assert!(result.is_err_and(|fault| fault.cause.contains("not built yet") && !fault.fix.is_empty()));
        }
        check(&Wasmi);
        #[cfg(feature = "mods-fast")]
        check(&Wasmtime);
    }
}
