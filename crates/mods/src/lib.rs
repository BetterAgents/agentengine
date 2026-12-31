#![doc = include_str!("../README.md")]

mod module;
mod running;
mod runtime;

use agentengine_core::{Fault, Result};
pub use agentengine_mod::{ABI, Act, Call, Map, Value, pack};
pub use running::{Running, action};
use std::sync::Arc;

/// A runtime that opens a guest module with explicit limits.
pub trait Sandbox {
    /// Validate and compile a module. Nothing of it runs. Start it with the same limit of memory.
    fn compile(&self, wasm: &[u8], limits: Limits) -> Result<Arc<dyn Module>>;
    /// Compile the module and start a fresh instance.
    fn open(&self, wasm: &[u8], limits: Limits) -> Result<Box<dyn Instance>> {
        self.compile(wasm, limits)?.start(limits)
    }
}

/// A compiled module, to start as often as needed.
pub trait Module: Send + Sync {
    /// Allocate a fresh instance.
    fn start(&self, limits: Limits) -> Result<Box<dyn Instance>>;
}

/// Raw ABI 1 calls. Use [`Running`] for checked requests, saves and recovery.
pub trait Instance: Send {
    /// A tick starts a new budget. Its answers share all remaining fuel and log space.
    fn call(&mut self, what: Call, bytes: &[u8]) -> Result<Vec<u8>, Trap>;
    /// Work since startup or the last tick, including any questions.
    fn spent(&self) -> Spent;
    /// The current tick's diagnostics, if any.
    fn log(&self) -> &str {
        ""
    }
    /// Whether one more question of so many bytes has place in this tick: in the calls, in the bytes and in the fuel,
    /// as far as the earlier questions of the tick tell what one takes.
    fn has_room(&self, _bytes: usize) -> bool {
        true
    }
    /// Start accounting before the host checks a scheduled tick's inputs.
    /// The subsequent [`Call::Tick`] uses this same budget.
    fn prepare_tick(&mut self) -> Result<()> {
        Ok(())
    }
    /// Add fuel to what is left of this tick, to read what the host is about to send. The next tick has none of it.
    fn grant(&mut self, _fuel: u64) -> Result<()> {
        Ok(())
    }
    /// Start an answer-only tick when a mod's tick interval skips this one.
    fn skip_tick(&mut self) -> Result<()> {
        Ok(())
    }
    /// Discard the store and rerun startup from the same compiled module.
    /// The next begin and tick share this new budget.
    fn restart(&mut self) -> Result<()> {
        Err(Fault::new("this sandbox cannot restart a mod").fix("open a new instance"))
    }
    /// Function names supplied by the module for diagnostics.
    fn functions(&self) -> &str {
        "mod_abi, mod_space, mod_call"
    }
}

/// A failed guest call. Discard any actions from that call.
pub type Trap = Fault;

/// Cost of startup or of the current tick, including all its answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    /// Bytes of guest memory.
    pub memory: usize,
    /// Units of execution used.
    pub fuel: u64,
    /// How many units it had beside [`Limits::fuel`], to read what came at once after its start or a failure.
    pub granted: u64,
}

impl Spent {
    /// The fuel that counts against [`Limits::fuel`].
    pub fn own(&self) -> u64 {
        self.fuel.saturating_sub(self.granted)
    }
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
    /// Calls per tick: a tick, a new beginning and the questions.
    pub calls: usize,
    /// Bytes of all answers in a tick. A question has no room either if there were more bytes of requests.
    pub bytes: usize,
    /// Values and keys in all answers of a tick. What a mod keeps after them may have as many once more.
    pub values: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 16 * 1024 * 1024,
            fuel: 8_000_000,
            answer: pack::DEFAULT_REPLY,
            calls: pack::MAX_CALLS,
            bytes: pack::MAX_BYTES,
            values: pack::MAX_NODES,
        }
    }
}

/// An answer recorded in the order in which the game asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// Hash of the name and the value of the question. Equal ones in a tick are told apart by their order.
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

/// Compiling runtime for guest modules.
#[cfg(feature = "mods-fast")]
pub struct Wasmtime;
