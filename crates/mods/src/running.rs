//! The transactional part of the ABI. Nobody outside this module needs to
//! synchronize a dictionary, reconstruct a read delta or commit a partial reply.

use crate::{Act, Call, Fault, Instance, Limits, Map, Result, Sandbox, Spent, Value, pack};
use agentengine_core::closest;

const ACTS: usize = 256;
const STOP: u8 = 60;
// A recovery shares its input budget with the tick. Leave room for [ {}, [] ].
const BEGIN_BYTES: usize = pack::MAX_BYTES - 6;

// A skipped tick with no questions does not break a run of failures.
#[derive(PartialEq)]
enum Outcome {
    Idle,
    Ran,
    Failed,
    RecoveryOnly,
    NoMoreAnswers,
}

// Track Begin separately so only its overhead can trigger fallback.
struct Recovery {
    begin: usize,
    sent: usize,
}

/// One named mod, its most recent good save and the snapshot it can currently read.
/// The game remains responsible for checking the permissions of every [`Act`].
pub struct Running {
    name: String,
    guest: Box<dyn Instance>,
    settings: Value,
    settings_budget: pack::BeginBudget,
    kept: Vec<u8>,
    reads: Map<String, Value>,
    snapshot_budget: pack::BeginBudget,
    send: pack::Encoder,
    receive: pack::Decoder,
    numbers: pack::NumericChanges,
    outcome: Outcome,
    recovery: Option<Recovery>,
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
    if bytes.len() > pack::MAX_KEEP {
        return Err(protocol("saved data exceeds 64 KiB"));
    }
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    pack::decode(bytes).map_err(protocol)
}

fn snapshot(budget: pack::BeginBudget, reads: &Map<String, Value>) -> Result<pack::BeginBudget> {
    if reads.len() > pack::MAX_READS {
        return Err(Fault::new("more than 10000 paths for one mod").fix("narrow the reads in mod.toml"));
    }
    budget.with_reads(reads).map_err(restore_error)
}

fn restore_error(reason: impl std::fmt::Display) -> Fault {
    Fault::new(format!("cannot restore the mod in one begin packet: {reason}"))
        .fix("reduce the saved fields, settings or permitted reads")
}

fn check_begin(bytes: usize) -> Result<()> {
    if bytes > BEGIN_BYTES {
        return Err(restore_error("begin and an empty tick exceed 1 MiB"));
    }
    Ok(())
}

impl Running {
    /// Start a mod with no previous reads. Use [`Self::restore`] when a saved
    /// snapshot may be needed before the next scheduled tick.
    /// Pass an empty slice for a new mod, and an object for settings.
    pub fn open(
        sandbox: &dyn Sandbox,
        name: &str,
        wasm: &[u8],
        limits: Limits,
        kept: &[u8],
        settings: Value,
    ) -> Result<Self> {
        Self::restore(sandbox, name, wasm, limits, kept, settings, &Map::new())
    }

    /// Restore the save and the permitted reads from the last scheduled tick.
    /// Remove any paths the mod no longer has permission to read first.
    pub fn restore(
        sandbox: &dyn Sandbox,
        name: &str,
        wasm: &[u8],
        limits: Limits,
        kept: &[u8],
        settings: Value,
        reads: &Map<String, Value>,
    ) -> Result<Self> {
        let previous = saved(kept).map_err(|e| named(name, e))?;
        if !settings.is_object() {
            return Err(named(name, protocol("expected an object of settings")));
        }
        let settings_budget = pack::BeginBudget::new(&settings).map_err(|e| named(name, restore_error(e)))?;
        let snapshot_budget = snapshot(settings_budget, reads).map_err(|e| named(name, e))?;
        snapshot_budget.with_keep(&previous).map_err(|e| named(name, restore_error(e)))?;
        let mut reads = reads.clone();
        reads.sort_keys();
        let guest = sandbox.open(wasm, limits).map_err(|e| named(name, e))?;
        let mut running = Self {
            name: name.to_owned(),
            guest,
            settings,
            settings_budget,
            kept: kept.to_vec(),
            reads,
            snapshot_budget,
            send: pack::Encoder::default(),
            receive: pack::Decoder::default(),
            numbers: pack::NumericChanges::default(),
            outcome: Outcome::Idle,
            recovery: None,
            failures: 0,
            last_log: String::new(),
        };
        running.begin(previous).map_err(|e| running.trap("begin", e))?;
        Ok(running)
    }

    fn begin(&mut self, kept: Value) -> Result<usize> {
        let begin = Value::Array(vec![kept, self.settings.clone(), Value::Object(self.reads.clone())]);
        let bytes = self.send.encode(&begin).map_err(restore_error)?;
        check_begin(bytes.len())?;
        if !self.invoke(Call::Begin, &bytes)?.is_null() {
            return Err(protocol("begin must return null"));
        }
        Ok(bytes.len())
    }

    fn next(&mut self) -> Result<()> {
        self.recovery = None;
        if let Some(line) = self.guest.log().lines().next_back() {
            self.last_log = line.to_owned();
        }
        if self.outcome == Outcome::Failed {
            self.guest.restart()?;
            self.send = pack::Encoder::default();
            self.receive = pack::Decoder::default();
            let begin = self.begin(saved(&self.kept)?)?;
            self.recovery = Some(Recovery { begin, sent: 0 });
        } else if matches!(self.outcome, Outcome::Ran | Outcome::NoMoreAnswers) {
            // At least one call succeeded and none failed inside the guest.
            self.failures = 0;
        }
        self.outcome = Outcome::Idle;
        Ok(())
    }

    /// Give this mod its full permitted snapshot. Only changed values and removed
    /// paths cross into the guest. No action escapes from a malformed reply.
    /// If the error signals [`Self::recovery_only`], retry the same snapshot
    /// next game tick, even if the mod's interval would ordinarily skip it.
    pub fn tick(&mut self, reads: &Map<String, Value>) -> Result<Vec<Act>> {
        if self.disabled() {
            return Err(self.stopped());
        }
        self.run_tick(reads).map_err(|e| self.trap("tick", e))
    }

    fn run_tick(&mut self, reads: &Map<String, Value>) -> Result<Vec<Act>> {
        self.next()?;
        self.guest.prepare_tick()?;
        let budget = snapshot(self.settings_budget, reads)?;
        // Recovery has an additional aggregate allowance check. Use the
        // general codec there, including its dictionary rollback.
        if self.recovery.is_none()
            && let Some(bytes) = self.numbers.encode(&self.send, &self.reads, reads)
        {
            let reply = self.invoke(Call::Tick, &bytes)?;
            let actions = self.finish_tick(reply, reads, budget)?;
            self.numbers.apply(&mut self.reads);
            return Ok(actions);
        }
        let changes = reads
            .iter()
            .filter(|(key, value)| self.reads.get(*key).is_none_or(|old| !pack::same(old, value)))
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
        let reply = self.exchange(Call::Tick, &request)?;
        let [Value::Object(changes), _] = pair(request)? else { return Err(protocol("expected changed paths")) };
        let actions = self.finish_tick(reply, reads, budget)?;
        if has_removals {
            self.reads.retain(|path, _| reads.contains_key(path));
        }
        let before = self.reads.len();
        self.reads.extend(changes);
        if self.reads.len() != before {
            self.reads.sort_keys();
        }
        Ok(actions)
    }

    fn finish_tick(&mut self, reply: Value, reads: &Map<String, Value>, budget: pack::BeginBudget) -> Result<Vec<Act>> {
        let [actions, kept] = pair(reply)?;
        let Value::Array(actions) = actions else { return Err(protocol("expected a list of actions")) };
        if actions.len() > ACTS {
            return Err(Fault::new("more than 256 actions in one tick").fix("spread the requests over more ticks"));
        }
        let actions = actions.into_iter().map(action).collect::<Result<Vec<_>>>()?;
        self.commit(kept, Some((reads, budget)))?;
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
        if self.outcome == Outcome::Failed || self.fallback() {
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
        self.commit(kept, None)?;
        Ok(answer)
    }

    fn exchange(&mut self, what: Call, request: &Value) -> Result<Value> {
        let bytes = if let Some(recovery) = &mut self.recovery {
            let Some(bytes) = self.send.encode_after_begin(request, recovery.begin, recovery.sent).map_err(protocol)?
            else {
                // Only this request was withheld. Preserve the guest, earlier
                // calls, both dictionaries and all charges for the tick.
                if self.outcome == Outcome::Ran {
                    self.outcome = Outcome::NoMoreAnswers;
                    return Err(Fault::new("recovery leaves too little space for another question this tick")
                        .fix("keep the completed calls and use the game's own answer until the next tick"));
                }
                let fix = if what == Call::Tick {
                    self.guest.skip_tick()?;
                    "retry the same read snapshot on the next game tick"
                } else {
                    "use the game's own answer until the next tick"
                };
                self.outcome = Outcome::RecoveryOnly;
                return Err(Fault::new("recovery-only tick: begin and the next request exceed 1 MiB").fix(fix));
            };
            recovery.sent += bytes.len();
            bytes
        } else {
            self.send.encode(request).map_err(protocol)?
        };
        self.invoke(what, &bytes)
    }

    fn invoke(&mut self, what: Call, bytes: &[u8]) -> Result<Value> {
        let reply = self.guest.call(what, bytes)?;
        self.receive.decode(&reply).map_err(protocol)
    }

    fn commit(&mut self, kept: Value, next: Option<(&Map<String, Value>, pack::BeginBudget)>) -> Result<()> {
        let (reads, budget) = next.unwrap_or((&self.reads, self.snapshot_budget));
        let upper_bound = budget.with_keep(&kept).map_err(restore_error)?;
        let bytes = if kept.is_null() {
            Vec::new()
        } else {
            // A save cannot refer to any earlier message's dictionary.
            let bytes = pack::encode(&kept).map_err(protocol)?;
            if bytes.len() > pack::MAX_KEEP {
                return Err(Fault::new("mod keep exceeds 64 KiB").fix("save fewer fields or mark caches #[keep(skip)]"));
            }
            bytes
        };
        // Near the limit, count the actual bytes in the same key order and
        // with the same empty dictionary a replacement instance will see.
        if upper_bound > BEGIN_BYTES {
            let mut reads = reads.clone();
            reads.sort_keys();
            let begin = Value::Array(vec![kept, self.settings.clone(), Value::Object(reads)]);
            check_begin(pack::encode(&begin).map_err(restore_error)?.len())?;
        }
        self.kept = bytes;
        self.snapshot_budget = budget;
        self.outcome = Outcome::Ran;
        Ok(())
    }

    fn trap(&mut self, at: &str, mut error: Fault) -> Fault {
        if self.fallback() {
            return named(&self.name, error);
        }
        self.outcome = Outcome::Failed;
        self.failures += 1;
        let mut cause = format!("{at} failed: {}; functions: {}", error.cause, self.guest.functions());
        if let Some(line) = self.guest.log().lines().next_back() {
            cause.push_str(&format!("; last log: {line}"));
        } else if self.disabled() && !self.last_log.is_empty() {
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
        } else if self.fallback() {
            Fault::new("no more questions fit in the recovery tick")
                .fix("use the game's own answer until the next tick")
        } else {
            Fault::new("an earlier call failed in this tick").fix("use the game's own answer until the next tick")
        };
        named(&self.name, error)
    }

    /// Independent packed bytes for a save, or an empty slice for no state.
    pub fn kept(&self) -> &[u8] {
        &self.kept
    }

    /// The most recent successful scheduled snapshot in lexical path order.
    /// Save it alongside [`Self::kept`] and pass it to [`Self::restore`].
    pub fn reads(&self) -> &Map<String, Value> {
        &self.reads
    }

    /// Whether only recovery ran this tick because the first request would
    /// exceed the aggregate input limit. The fresh instance remains ready.
    /// Retain a deferred tick's snapshot separately from [`Self::reads`].
    /// Use the game's answer for questions during this tick.
    pub fn recovery_only(&self) -> bool {
        self.outcome == Outcome::RecoveryOnly
    }

    fn fallback(&self) -> bool {
        matches!(self.outcome, Outcome::RecoveryOnly | Outcome::NoMoreAnswers)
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
