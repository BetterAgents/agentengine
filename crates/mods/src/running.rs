//! The transactional part of the ABI. Nobody outside this module needs to
//! synchronize a dictionary, reconstruct a read delta or commit a partial reply.

use crate::{Act, Call, Fault, Instance, Limits, Map, Result, Sandbox, Spent, Value, pack};
use agentengine_core::closest;

const KEEP: usize = 64 * 1024;
const READS: usize = 10_000;
const ACTS: usize = 256;
const STOP: u8 = 60;

// A skipped tick with no questions does not break a run of failures.
#[derive(PartialEq)]
enum Outcome {
    Idle,
    Ran,
    Failed,
}

/// One named mod, its most recent good save and the snapshot it can currently read.
/// The game remains responsible for checking the permissions of every [`Act`].
pub struct Running {
    name: String,
    guest: Box<dyn Instance>,
    settings: Value,
    kept: Vec<u8>,
    reads: Map<String, Value>,
    send: pack::Encoder,
    receive: pack::Decoder,
    outcome: Outcome,
    failures: u8,
    last_log: String,
}

fn protocol(reason: impl std::fmt::Display) -> Fault {
    Fault::new(format!("invalid ABI 1 value: {reason}")).fix("check the mod's request and reply format")
}

fn named(name: &str, mut error: Fault) -> Fault {
    error.cause = format!("mod `{name}`: {}", error.cause);
    error
}

fn saved(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > KEEP {
        return Err(protocol("saved data exceeds 64 KiB"));
    }
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    pack::decode(bytes).map_err(protocol)
}

impl Running {
    /// Start a new mod or restore it after loading, rewinding or reloading.
    /// Pass an empty slice for a new mod, and an object for settings.
    pub fn open(
        sandbox: &dyn Sandbox,
        name: &str,
        wasm: &[u8],
        limits: Limits,
        kept: &[u8],
        settings: Value,
    ) -> Result<Self> {
        let previous = saved(kept).map_err(|e| named(name, e))?;
        if !settings.is_object() {
            return Err(named(name, protocol("expected an object of settings")));
        }
        pack::check(&settings).map_err(|e| named(name, protocol(e)))?;
        let guest = sandbox.open(wasm, limits).map_err(|e| named(name, e))?;
        let mut running = Self {
            name: name.to_owned(),
            guest,
            settings,
            kept: kept.to_vec(),
            reads: Map::new(),
            send: pack::Encoder::default(),
            receive: pack::Decoder::default(),
            outcome: Outcome::Idle,
            failures: 0,
            last_log: String::new(),
        };
        running.begin(previous).map_err(|e| running.trap("begin", e))?;
        Ok(running)
    }

    fn begin(&mut self, kept: Value) -> Result<()> {
        let begin = Value::Array(vec![kept, self.settings.clone(), Value::Object(self.reads.clone())]);
        if !self.exchange(Call::Begin, &begin)?.is_null() {
            return Err(protocol("begin must return null"));
        }
        Ok(())
    }

    fn next(&mut self) -> Result<()> {
        if let Some(line) = self.guest.log().lines().next_back() {
            self.last_log = line.to_owned();
        }
        if self.outcome == Outcome::Failed {
            self.guest.restart()?;
            self.send = pack::Encoder::default();
            self.receive = pack::Decoder::default();
            self.begin(saved(&self.kept)?)?;
        } else if self.outcome == Outcome::Ran {
            // A whole tick succeeded, including all questions after tick().
            self.failures = 0;
        }
        self.outcome = Outcome::Idle;
        Ok(())
    }

    /// Give this mod its full permitted snapshot. Only changed values and removed
    /// paths cross into the guest. No action escapes from a malformed reply.
    pub fn tick(&mut self, reads: &Map<String, Value>) -> Result<Vec<Act>> {
        if self.disabled() {
            return Err(self.stopped());
        }
        self.run_tick(reads).map_err(|e| self.trap("tick", e))
    }

    fn run_tick(&mut self, reads: &Map<String, Value>) -> Result<Vec<Act>> {
        self.next()?;
        if reads.len() > READS {
            return Err(Fault::new("more than 10000 paths for one mod").fix("narrow the reads in mod.toml"));
        }
        pack::check_object(reads).map_err(protocol)?;
        let changes = reads
            .iter()
            .filter(|(key, value)| self.reads.get(*key).is_none_or(|old| !same(old, value)))
            .map(|(key, value)| (key.to_owned(), value.clone()))
            .collect();
        let removed: Vec<Value> = self
            .reads
            .keys()
            .filter(|path| !reads.contains_key(*path))
            .map(|path| Value::String(path.clone()))
            .collect();
        let has_removals = !removed.is_empty();
        let request = Value::Array(vec![Value::Object(changes), Value::Array(removed)]);
        let [actions, kept] = pair(self.exchange(Call::Tick, &request)?)?;
        let Value::Array(actions) = actions else { return Err(protocol("expected a list of actions")) };
        if actions.len() > ACTS {
            return Err(Fault::new("more than 256 actions in one tick").fix("spread the requests over more ticks"));
        }
        let actions = actions.into_iter().map(action).collect::<Result<Vec<_>>>()?;
        let [Value::Object(changes), _] = pair(request)? else { return Err(protocol("expected changed paths")) };
        self.commit(kept)?;
        if has_removals {
            self.reads.retain(|path, _| reads.contains_key(path));
        }
        self.reads.extend(changes);
        Ok(actions)
    }

    /// Start a tick where the mod's interval skips [`Self::tick`]. Questions
    /// still have a fresh budget and see the most recently supplied reads.
    pub fn skip_tick(&mut self) -> Result<()> {
        if self.disabled() {
            return Err(self.stopped());
        }
        self.next().and_then(|()| self.guest.skip_tick()).map_err(|e| self.trap("skip tick", e))
    }

    /// Ask one question using the remainder of the current tick's budget.
    pub fn answer(&mut self, question: &str, asked: Value) -> Result<Value> {
        if self.outcome == Outcome::Failed {
            return Err(self.stopped());
        }
        self.ask(question, asked).map_err(|e| self.trap("answer", e))
    }

    fn ask(&mut self, question: &str, asked: Value) -> Result<Value> {
        if question.len() > pack::MAX_BYTES {
            return Err(protocol("question name is too long"));
        }
        let request = Value::Array(vec![question.into(), asked]);
        let [answer, kept] = pair(self.exchange(Call::Answer, &request)?)?;
        self.commit(kept)?;
        Ok(answer)
    }

    fn exchange(&mut self, what: Call, request: &Value) -> Result<Value> {
        let request = self.send.encode(request).map_err(protocol)?;
        let reply = self.guest.call(what, &request)?;
        self.receive.decode(&reply).map_err(protocol)
    }

    fn commit(&mut self, kept: Value) -> Result<()> {
        if kept.is_null() {
            self.kept.clear();
        } else {
            // A save cannot refer to any earlier message's dictionary.
            let bytes = pack::encode(&kept).map_err(protocol)?;
            if bytes.len() > KEEP {
                return Err(Fault::new("mod keep exceeds 64 KiB").fix("save fewer fields or mark caches #[keep(skip)]"));
            }
            self.kept = bytes;
        }
        self.outcome = Outcome::Ran;
        Ok(())
    }

    fn trap(&mut self, at: &str, mut error: Fault) -> Fault {
        self.outcome = Outcome::Failed;
        self.failures += 1;
        let mut cause = format!("{at} failed: {}; functions: {}", error.cause, self.guest.functions());
        if let Some(line) = self.guest.log().lines().next_back() {
            self.last_log = line.to_owned();
        }
        if !self.last_log.is_empty() {
            cause.push_str(&format!("; last log: {}", self.last_log));
        }
        if self.disabled() {
            cause.push_str("; disabled after 60 consecutive failed ticks");
            error.fix = format!("{} and reload the mod", error.fix);
        }
        error.cause = cause;
        named(&self.name, error)
    }

    fn stopped(&self) -> Fault {
        let error = if self.disabled() {
            Fault::new("disabled after 60 consecutive failed ticks").fix("repair and reload the mod")
        } else {
            Fault::new("an earlier call failed in this tick").fix("use the game's own answer until the next tick")
        };
        named(&self.name, error)
    }

    /// Independent packed bytes for a save, or an empty slice for no state.
    pub fn kept(&self) -> &[u8] {
        &self.kept
    }

    /// Cost of startup or the current tick, including all its answers.
    pub fn spent(&self) -> Spent {
        self.guest.spent()
    }

    /// Diagnostic text for startup or the current tick.
    pub fn log(&self) -> &str {
        self.guest.log()
    }

    /// Whether 60 consecutive failed ticks have stopped this mod.
    pub fn disabled(&self) -> bool {
        self.failures >= STOP
    }
}

// A guest can observe the sign of zero and the order of fields. JSON
// equality ignores both, including when they occur inside another value.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() && b.is_f64() => {
            a.as_f64().map(f64::to_bits) == b.as_f64().map(f64::to_bits)
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|((key, a), (other, b))| key == other && same(a, b))
        }
        _ => a == b,
    }
}

fn pair(value: Value) -> Result<[Value; 2]> {
    if let Value::Array(items) = value {
        if let Ok(pair) = items.try_into() {
            return Ok(pair);
        }
    }
    Err(protocol("expected a result and a saved value"))
}

fn action(value: Value) -> Result<Act> {
    let Value::Array(args) = value else { return Err(protocol("expected an action array")) };
    let mut args = args.into_iter();
    let mut next = || args.next().ok_or_else(|| protocol("missing action argument"));
    let text = |value| match value {
        Value::String(text) => Ok(text),
        _ => Err(protocol("expected a text argument")),
    };
    let position = |value: Value| {
        if value
            .as_array()
            .is_some_and(|xyz| xyz.len() == 3 && xyz.iter().all(|v| v.as_f64().is_some_and(|n| (n as f32).is_finite())))
        {
            Ok(value)
        } else {
            Err(protocol("expected a position with three finite coordinates"))
        }
    };
    let name = text(next()?)?;
    let action = match name.as_str() {
        "send" => Act::Send(next()?),
        "write" => Act::Write { path: text(next()?)?, value: next()? },
        "spawn" => Act::Spawn { prefab: text(next()?)?, name: text(next()?)?, at: position(next()?)? },
        "remove" => Act::Remove { entity: text(next()?)? },
        "play" => {
            let sound = text(next()?)?;
            let at = next()?;
            Act::Play { sound, at: if at.is_null() { None } else { Some(position(at)?) } }
        }
        "tell" => Act::Tell(text(next()?)?),
        _ => {
            let name = &name[..name.floor_char_boundary(64)];
            let choices = ["send", "write", "spawn", "remove", "play", "tell"];
            return Err(Fault::new(format!("unknown action `{name}`")).fix(closest(name, choices.into_iter())));
        }
    };
    if args.next().is_some() {
        return Err(protocol("extra action arguments"));
    }
    Ok(action)
}
