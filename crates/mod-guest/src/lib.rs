#![doc = include_str!("../README.md")]
extern crate self as agentengine_mod;

mod acts;
mod finite;
#[cfg(not(target_arch = "wasm32"))]
mod native;
pub mod pack;
mod setting;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub use acts::{Act, Acts, vec3};
pub use agentengine_mod_derive::Keep;
#[doc(hidden)]
pub use finite::keep_field;
pub use serde_json::{self, Map, Value, json};
pub use setting::Setting;
use std::cell::RefCell;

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
    /// Say what to keep, once after the last answer of a tick.
    Keep = 3,
}

/// Fields that must survive a save, rewind, reload or trap. Derive this on a
/// struct with named fields. New fields start with their default values.
pub trait Keep {
    /// The value to keep after a tick, and once more after its answers. Null clears it.
    /// An answer may be the first call after restoring a custom save.
    fn keep(&self) -> Result<Value, String>;

    /// Restore a non-null value on a fresh mod, before [`Mod::begin`].
    fn restore(&mut self, _kept: Value) -> Result<(), String> {
        Ok(())
    }
}

/// Code called by the game. Unchanged fields stay in memory between calls.
pub trait Mod: Keep {
    /// Called once with settings and any restored fields in place.
    fn begin(&mut self, _game: &Game) {}

    /// Inspect the current values and ask the game to do things.
    fn tick(&mut self, _game: &Game, _act: &mut Acts) {}

    /// Modify a value from the game. The default leaves it alone.
    fn answer(&mut self, _game: &Game, _question: &str, asked: Value) -> Value {
        asked
    }
}

/// A read-only view of the paths and settings supplied to this mod.
pub struct Game {
    reads: Map<String, Value>,
    settings: Value,
    /// Paths with nothing behind them, and how many of them the host knows.
    missed: RefCell<(Vec<String>, usize)>,
}

impl Game {
    fn new(reads: Map<String, Value>, settings: Value) -> Self {
        Self { reads, settings, missed: RefCell::default() }
    }

    /// The value at a path, which can also be a part of a larger one that the mod reads: `world/hall` has
    /// `world/hall/lamp/power` in it. A path can disappear, for example when its entity leaves the scene.
    /// The game tells the author of a path that no right in `reads` stands for.
    pub fn get(&self, path: &str) -> Option<&Value> {
        let inside = || {
            let mut ends = path.rmatch_indices('/').map(|(at, _)| at);
            ends.find_map(|at| part(self.reads.get(&path[..at])?, &path[at + 1..]))
        };
        let found = self.reads.get(path).or_else(inside);
        if found.is_none() {
            let (missed, _) = &mut *self.missed.borrow_mut();
            if missed.len() < MISSED && path.len() <= 512 && !missed.iter().any(|known| known == path) {
                missed.push(path.to_owned());
            }
        }
        found
    }

    /// Those that were not told yet.
    #[cfg(target_arch = "wasm32")]
    fn take_missed(&self) -> Vec<Value> {
        let (missed, told) = &mut *self.missed.borrow_mut();
        missed[std::mem::replace(told, missed.len())..].iter().cloned().map(Value::String).collect()
    }

    /// All visible paths, including unchanged ones, in lexical order.
    pub fn reads(&self) -> &Map<String, Value> {
        &self.reads
    }

    /// A finite number, or zero when missing or out of range.
    pub fn f32(&self, path: &str) -> f32 {
        self.get(path).and_then(Value::as_f64).map(|x| x as f32).filter(|x| x.is_finite()).unwrap_or(0.)
    }

    /// A setting from `[settings]` in mod.toml: a whole number, a number, yes or no, or a text. One that is not there
    /// or has another type stops the mod, and the game says which one it was.
    pub fn setting<T: Setting>(&self, name: &str) -> T {
        setting::read(self.settings.get(name), name).unwrap_or_else(|reason| stop(&reason))
    }

    /// All settings.
    pub fn settings(&self) -> &Value {
        &self.settings
    }
}

/// So many paths without a value are told of one mod.
const MISSED: usize = 16;

/// A part of a value, as a path names it.
fn part<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('/').try_fold(value, |value, key| match value {
        Value::Object(parts) => parts.get(key),
        Value::Array(items) => {
            // A vector is a list, and a path has names for its numbers.
            let named = || ["x", "y", "z", "w"].iter().position(|name| *name == key).filter(|_| items.len() <= 4);
            items.get(key.parse().ok().or_else(named)?)
        }
        _ => None,
    })
}

fn stop(reason: &str) -> ! {
    #[cfg(target_arch = "wasm32")]
    wasm::fail(reason);
    #[cfg(not(target_arch = "wasm32"))]
    panic!("{reason}")
}

/// Exercise a mod in an ordinary Rust test. The Wasm exports use these same calls.
pub struct Try<T> {
    program: T,
    game: Game,
    begun: bool,
    staged: Option<Map<String, Value>>,
    saved: Option<Result<Value, String>>,
    output: pack::Encoder,
    #[cfg(not(target_arch = "wasm32"))]
    packets: native::Packets,
}

impl<T: Mod> Try<T> {
    /// Begin on the first tick or question, after setting up the test.
    pub fn new(program: T) -> Self {
        let game = Game::new(Map::new(), Value::Object(Map::new()));
        Self {
            program,
            game,
            begun: false,
            staged: None,
            saved: None,
            output: pack::Encoder::default(),
            #[cfg(not(target_arch = "wasm32"))]
            packets: native::Packets::default(),
        }
    }

    /// Stage a path for the first scheduled tick. Begin sees no initial reads.
    pub fn set(mut self, path: &str, value: impl Into<Value>) -> Self {
        self.put(path, value);
        self
    }

    /// Give the mod a setting before play.
    pub fn setting(mut self, name: &str, value: impl Into<Value>) -> Self {
        if let Some(value) = self.edit(value.into()) {
            self.game.settings[name] = value;
        }
        self
    }

    // Refuse values that cannot even fit alone. The full packet is checked
    // at call time, after all the staged edits have been made.
    fn edit(&mut self, value: Value) -> Option<Value> {
        #[cfg(not(target_arch = "wasm32"))]
        let value = match native::checked(value) {
            Ok(value) => value,
            Err(error) => {
                if !self.failed() {
                    self.reject(error);
                }
                return None;
            }
        };
        (!self.failed()).then_some(value)
    }

    fn staged(&mut self) -> &mut Map<String, Value> {
        self.staged.get_or_insert_with(|| self.game.reads.clone())
    }

    /// Change one path for the next scheduled tick.
    pub fn put(&mut self, path: &str, value: impl Into<Value>) {
        if let Some(value) = self.edit(value.into()) {
            self.staged().insert(path.to_owned(), value);
        }
    }

    /// Remove a path at the next scheduled tick, distinct from setting it to null.
    pub fn remove(&mut self, path: &str) {
        if !self.failed() {
            self.staged().shift_remove(path);
        }
    }

    fn begin(&mut self) {
        if !self.begun {
            self.program.begin(&self.game);
            self.begun = true;
        }
    }

    fn failed(&self) -> bool {
        matches!(self.saved, Some(Err(_)))
    }

    fn reject(&mut self, error: String) {
        self.staged = None;
        self.saved = Some(Err(error));
    }

    // Native and Wasm execution decide what to save in the same call. Wasm
    // hands it to the host for validation, while Try holds onto the result.
    fn run_tick(&mut self) -> Result<(Acts, Value), String> {
        let mut acts = Acts::default();
        self.program.tick(&self.game, &mut acts);
        #[cfg(not(target_arch = "wasm32"))]
        native::check_actions(&mut acts.items)?;
        let kept = acts.kept.take().unwrap_or_else(|| self.program.keep())?;
        Ok((acts, kept))
    }

    fn run_answer(&mut self, question: &str, asked: Value) -> Result<Value, String> {
        let answer = self.program.answer(&self.game, question, asked);
        #[cfg(not(target_arch = "wasm32"))]
        let answer = native::checked(answer)?;
        Ok(answer)
    }

    fn checked_save(&self, kept: Value) -> Result<Value, String> {
        if let Err(error) = pack::BeginBudget::new(&self.game.settings)
            .and_then(|budget| budget.with_reads(&self.game.reads))
            .and_then(|budget| budget.save(&kept, &self.game.settings, &self.game.reads))
        {
            #[cfg(not(target_arch = "wasm32"))]
            native::discard(kept);
            return Err(error.to_string());
        }
        Ok(kept)
    }

    fn commit<R>(&mut self, result: Result<(R, Value), String>, packet: impl FnOnce(&R, &Value) -> Value) -> Option<R> {
        let result = result.and_then(|(reply, kept)| {
            let kept = self.checked_save(kept)?;
            // A reply uses the live dictionary. Its other field can also
            // consume the space needed for an otherwise valid save.
            let packet = packet(&reply, &kept);
            let len = self.output.encode(&packet).map_err(|e| e.to_string())?.len();
            if len > pack::DEFAULT_REPLY {
                return Err("mod reply exceeds 256 KiB".into());
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.packets.reply(len)?;
            Ok((reply, kept))
        });
        match result {
            Ok((reply, kept)) => {
                self.saved = Some(Ok(kept));
                Some(reply)
            }
            Err(error) => {
                self.reject(error);
                None
            }
        }
    }

    /// Run a tick. A failed call discards the actions and new reads. Inspect
    /// [`Self::kept`] for the error and [`Self::load`] a good save to continue.
    pub fn tick(&mut self) -> Acts {
        if self.failed() {
            return Acts::default();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(error) = self.check_tick() {
            self.reject(error);
            return Acts::default();
        }
        self.begin();
        let previous = self.staged.take().map(|mut reads| {
            reads.sort_keys();
            std::mem::replace(&mut self.game.reads, reads)
        });
        let result = self.run_tick().and_then(|(mut acts, kept)| {
            if let Err(error) = acts.validate() {
                #[cfg(not(target_arch = "wasm32"))]
                native::discard(kept);
                return Err(error.to_string());
            }
            Ok((acts, kept))
        });
        let packet = |acts: &Acts, kept: &Value| {
            let acts = acts.items.iter().cloned().map(Act::into_value).collect();
            Value::Array(vec![acts, kept.clone()])
        };
        if let Some(acts) = self.commit(result, packet) {
            return acts;
        }
        if let Some(reads) = previous {
            self.game.reads = reads;
        }
        Acts::default()
    }

    /// Ask a question. Return the original value if the call failed. In the game a mod says once after all answers of
    /// a tick what it keeps. Here that is checked after each.
    pub fn answer(&mut self, question: &str, asked: Value) -> Value {
        if self.failed() {
            return asked;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(error) = self.check_answer(question, &asked) {
            self.reject(error);
            return asked;
        }
        self.begin();
        let result = self.run_answer(question, asked.clone()).and_then(|answer| Ok((answer, self.program.keep()?)));
        self.commit(result, |answer, _| answer.clone()).unwrap_or(asked)
    }

    /// The last save or save error. Before the first tick or answer, check
    /// what this mod would save with its current settings and scheduled reads.
    pub fn kept(&self) -> Result<Value, String> {
        if let Some(result) = &self.saved {
            return result.clone();
        }
        self.checked_save(self.program.keep()?)
    }

    /// Start a fresh instance with the same settings and last scheduled reads.
    /// Pending edits survive a clean load. A failed tick or answer has
    /// already discarded them. A rejected load leaves this instance intact.
    pub fn load(&mut self, kept: Value) -> Result<(), String>
    where
        T: Default,
    {
        let kept = self.checked_save(kept)?;
        #[cfg(not(target_arch = "wasm32"))]
        let packets = native::Packets::begin(&self.game, &kept)?;
        let mut fresh = T::default();
        if !kept.is_null() {
            fresh.restore(kept)?;
        }
        self.program = fresh;
        self.saved = None;
        self.output = pack::Encoder::default();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.packets = packets;
        }
        self.begun = false;
        self.begin();
        Ok(())
    }
}

/// Write a diagnostic. The host accepts up to 4096 UTF-8 bytes per tick.
pub fn log(text: &str) {
    #[cfg(target_arch = "wasm32")]
    wasm::log(text);
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{text}");
}

#[doc(hidden)]
#[cfg(target_arch = "wasm32")]
pub use wasm::Guest;

/// Export a [`Default`] mod from a Wasm `cdylib`. Native tests use [`Try`] directly.
#[macro_export]
macro_rules! export {
    ($program:ty) => {
        $crate::export!(@entry $program, call);
    };
    (@entry $program:ty, $call:ident) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            ::std::thread_local! {
                static GUEST: ::std::cell::RefCell<$crate::Guest<$program>> =
                    ::std::cell::RefCell::new($crate::Guest::default());
            }

            #[allow(unsafe_code)]
            #[unsafe(no_mangle)]
            pub extern "C" fn mod_abi() -> i32 {
                $crate::ABI
            }

            #[allow(unsafe_code)]
            #[unsafe(no_mangle)]
            pub extern "C" fn mod_space(len: i32) -> i32 {
                GUEST.with_borrow_mut(|guest| guest.space(len))
            }

            #[allow(unsafe_code)]
            #[unsafe(no_mangle)]
            pub extern "C" fn mod_call(what: i32, ptr: i32, len: i32) -> i64 {
                GUEST.with_borrow_mut(|guest| guest.$call(what, ptr, len))
            }
        };
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_numbers_of_the_first_abi() {
        assert_eq!(ABI, 1);
        assert_eq!([Call::Begin, Call::Tick, Call::Answer, Call::Keep].map(|call| call as i32), [0, 1, 2, 3]);
    }

    #[test]
    fn a_path_leads_into_a_larger_value() {
        let Value::Object(reads) = json!({
            "world/hall": {"lamp": {"power": 2.5}, "transform": {"at": [1, 2, 3]}, "bag": ["key", "map"]},
            "life": 7,
            "gone": null,
        }) else {
            unreachable!()
        };
        let game = Game::new(reads, json!({}));
        assert_eq!(game.f32("world/hall/lamp/power"), 2.5);
        assert_eq!((game.f32("world/hall/transform/at/y"), game.f32("world/hall/transform/at/2")), (2., 3.));
        assert_eq!(game.get("world/hall/bag/1"), Some(&json!("map")));
        assert_eq!(game.get("gone"), Some(&Value::Null));
        assert!(game.missed.borrow().0.is_empty());
        let wrong = ["world/hall/lamp/colour", "world/hall/bag/2", "world/gate", "life/x", "world", "", "life/x"];
        assert!(wrong.iter().all(|path| game.get(path).is_none()));
        assert_eq!(game.missed.borrow().0, wrong[..6]);
        (0..100).for_each(|n| _ = game.get(&n.to_string()));
        assert_eq!(game.missed.borrow().0.len(), MISSED);
    }

    #[test]
    fn a_setting_has_the_type_that_the_mod_reads() {
        let game =
            Game::new(Map::new(), json!({"count": 3, "strength": 2.5, "loud": true, "label": "hall", "low": -1}));
        assert_eq!((game.setting::<u32>("count"), game.setting::<f32>("count")), (3, 3.));
        assert_eq!((game.setting::<f64>("strength"), game.setting::<i64>("low")), (2.5, -1));
        assert!(game.setting::<bool>("loud") && game.setting::<String>("label") == "hall");
        let wrong = |name: &str| setting::read::<u32>(game.settings().get(name), name).unwrap_err();
        for name in ["strength", "loud", "label", "low"] {
            assert!(wrong(name).contains("a whole number from 0 to 4294967295"), "{}", wrong(name));
        }
        assert!(wrong("cuont").contains("there is no setting `cuont`"));
        assert!(std::panic::catch_unwind(|| Game::new(Map::new(), json!({"n": "x"})).setting::<f32>("n")).is_err());
    }
}
