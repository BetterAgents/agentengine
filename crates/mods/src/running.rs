//! The transactional part of the ABI. Nobody outside this module needs to
//! synchronize a dictionary, reconstruct a read delta or commit a partial reply.

use crate::{Act, Call, Fault, Instance, Limits, Map, Module, Result, Sandbox, Spent, Value, pack};
use agentengine_core::closest;

/// So many failed ticks among the last ones switch a mod off. A good one in between does not hide them.
const STOP: u32 = 60;
const LAST: u32 = 120;
/// So many paths without a value are taken from one reply.
const MISSED: usize = 16;

// A skipped tick with no questions is not counted.
#[derive(PartialEq)]
enum Outcome {
    Idle,
    Ran,
    Failed,
    RecoveryOnly,
    NoMoreAnswers,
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
    /// So many values and keys it may still say in this tick, and in each tick.
    values: (usize, usize),
    numbers: pack::NumericChanges,
    outcome: Outcome,
    /// The bytes of the begin that has come before in this tick. Only its overhead can trigger fallback.
    recovery: Option<usize>,
    /// No tick has shown it anything since [`Self::start`].
    is_new: bool,
    /// So much fuel may still come in this tick for what it is sent.
    extra: u64,
    /// It has answered since it last said what it keeps.
    asked: bool,
    missed: Vec<String>,
    /// One bit for each of the last ticks, the newest in the lowest place.
    failed: u128,
    last_log: String,
}

/// What a mod in Rust needs to read a key or a path, a value and a byte.
/// `the_fuel_to_read_what_is_sent_comes_with_a_load` has each kind of value.
const KEY: u64 = 22_000;
const VALUE: u64 = 9_000;
const BYTE: u64 = 110;
/// The most of it after a failure, as that can come again and again.
const AGAIN: u64 = 16_000_000;

/// For this value and all in it.
fn reading(value: &Value) -> u64 {
    VALUE
        + match value {
            Value::Array(items) => items.iter().map(reading).sum(),
            Value::Object(map) => map.values().map(|value| KEY + reading(value)).sum(),
            _ => 0,
        }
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

fn restore_error(reason: impl std::fmt::Display) -> Fault {
    Fault::new(format!("cannot restore the mod in one begin packet: {reason}"))
        .fix("mark caches #[keep(skip)], reduce settings or narrow the reads in mod.toml")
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
        let module = sandbox.compile(wasm, limits).map_err(|e| named(name, e))?;
        Self::start(&*module, name, limits, kept, settings, reads)
    }

    /// Like [`Self::restore`], with a module that is compiled already.
    pub fn start(
        module: &dyn Module,
        name: &str,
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
        let snapshot_budget = settings_budget.with_reads(reads).map_err(|e| named(name, restore_error(e)))?;
        snapshot_budget.with_keep(&previous).map_err(|e| named(name, restore_error(e)))?;
        let mut reads = reads.clone();
        reads.sort_keys();
        let guest = module.start(limits).map_err(|e| named(name, e))?;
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
            values: (limits.values, limits.values),
            numbers: pack::NumericChanges::default(),
            outcome: Outcome::Idle,
            recovery: None,
            is_new: true,
            extra: u64::MAX,
            asked: false,
            missed: Vec::new(),
            failed: 0,
            last_log: String::new(),
        };
        running.begin(previous).map_err(|e| running.trap("begin", e))?;
        Ok(running)
    }

    fn begin(&mut self, kept: Value) -> Result<usize> {
        let begin = Value::Array(vec![kept, self.settings.clone(), Value::Object(self.reads.clone())]);
        let bytes = self.send.encode(&begin).map_err(restore_error)?;
        pack::check_begin_size(bytes.len()).map_err(restore_error)?;
        self.grant(&begin, bytes.len())?;
        if !self.invoke(Call::Begin, &bytes)?.is_null() {
            return Err(protocol("begin must return null"));
        }
        Ok(bytes.len())
    }

    fn next(&mut self) -> Result<()> {
        self.recovery = None;
        self.asked = false;
        self.values.0 = self.values.1;
        self.extra = if self.is_new { u64::MAX } else { 0 };
        let is_idle = matches!(self.outcome, Outcome::Idle | Outcome::RecoveryOnly);
        if !is_idle || self.failed & 1 == 1 {
            self.failed = self.failed << 1 & ((1 << LAST) - 1);
        }
        if let Some(line) = self.guest.log().lines().next_back() {
            self.last_log = line.to_owned();
        }
        if self.outcome == Outcome::Failed {
            self.guest.restart()?;
            (self.is_new, self.extra) = (false, AGAIN);
            self.send = pack::Encoder::default();
            self.receive = pack::Decoder::default();
            self.recovery = Some(self.begin(saved(&self.kept)?)?);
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
        let budget = self.settings_budget.with_reads(reads).map_err(restore_error)?;
        self.is_new = false;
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
        let mut changes: Map<_, _> = reads
            .iter()
            .filter(|(key, value)| self.reads.get(*key).is_none_or(|old| !pack::same(old, value)))
            .map(|(key, value)| (key.to_owned(), value.clone()))
            .collect();
        // Match the order of numeric updates even on the recovery tick.
        // Fields inside a changed value retain the order the caller supplied.
        changes.sort_keys();
        let removed: Vec<Value> = self
            .reads
            .keys()
            .filter(|path| !reads.contains_key(*path))
            .map(|path| Value::String(path.clone()))
            .collect();
        let has_removals = !removed.is_empty();
        let request = Value::Array(vec![Value::Object(changes), Value::Array(removed)]);
        let reply = self.exchange(&request)?;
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
        let Value::Array(mut parts) = reply else { return Err(protocol("expected actions and a saved value")) };
        let missed = if parts.len() == 3 { parts.pop() } else { None };
        let missed = missed.map(texts).transpose()?;
        let [actions, kept] = pair(Value::Array(parts))?;
        let Value::Array(actions) = actions else { return Err(protocol("expected a list of actions")) };
        pack::check_action_count(actions.len())
            .map_err(|e| Fault::new(e.to_string()).fix("spread the requests over more ticks"))?;
        let actions = actions.into_iter().map(action).collect::<Result<Vec<_>>>()?;
        self.commit(kept, Some((reads, budget)))?;
        self.missed.extend(missed.into_iter().flatten().take(MISSED - self.missed.len()));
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

    /// Ask one question using the remainder of the current tick's budget. If there is no room for it, the error counts
    /// as no failure, and [`Self::no_more_answers`] is true. Call [`Self::settle`] after the last question of a tick.
    pub fn answer(&mut self, question: &str, asked: Value) -> Result<Value> {
        if self.outcome == Outcome::Failed || self.fallback() {
            return Err(self.stopped());
        }
        self.ask(question, asked).map_err(|e| self.trap("answer", e))
    }

    fn ask(&mut self, question: &str, asked: Value) -> Result<Value> {
        let request = Value::Array(vec![question.into(), asked]);
        let guest = &self.guest;
        // A question that is too large is no mistake of the mod either.
        let has_values = self.values.0 >= self.values.1 / 4;
        let Ok(Some(bytes)) = self.send.encode_if(&request, |len| has_values && guest.has_room(len)) else {
            // Preserve the guest, earlier calls, both dictionaries and all charges for the tick.
            if self.recovery.is_some() && self.outcome == Outcome::Idle {
                self.outcome = Outcome::RecoveryOnly;
                return Err(Fault::new("recovery-only tick: begin leaves no room for this question")
                    .fix("use the game's own answer until the next tick"));
            }
            self.outcome = Outcome::NoMoreAnswers;
            return Err(full());
        };
        let answer = self.invoke(Call::Answer, &bytes)?;
        self.outcome = Outcome::Ran;
        self.asked = true;
        Ok(answer)
    }

    /// Learn what the mod keeps after the answers of this tick. Without an answer this does nothing. After a failed
    /// answer or a failure here the mod goes on from what it has kept at the end of its [`Self::tick`].
    pub fn settle(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.asked) || self.outcome == Outcome::Failed {
            return Ok(());
        }
        self.outcome = Outcome::Ran;
        let kept = self.invoke(Call::Keep, &[]);
        kept.and_then(|kept| self.commit(kept, None)).map_err(|e| self.trap("keep", e))
    }

    fn exchange(&mut self, request: &Value) -> Result<Value> {
        let bytes = if let Some(begin) = self.recovery {
            let Some(bytes) = self.send.encode_after_begin(request, begin, 0).map_err(protocol)? else {
                // Only this request was withheld.
                self.guest.skip_tick()?;
                self.outcome = Outcome::RecoveryOnly;
                return Err(Fault::new("recovery-only tick: begin and the next request exceed 1 MiB")
                    .fix("retry the same read snapshot on the next game tick"));
            };
            bytes
        } else {
            self.send.encode(request).map_err(protocol)?
        };
        self.grant(request, bytes.len())?;
        self.invoke(Call::Tick, &bytes)
    }

    /// A mod that begins gets everything at once that it otherwise gets bit by bit, so it has fuel to read that beside
    /// its own. Without it one that sees a large world would fail after each load, and again after each failure.
    fn grant(&mut self, sent: &Value, bytes: usize) -> Result<()> {
        if self.extra == 0 {
            return Ok(());
        }
        // Both what it has kept and what it may read are maps, and each path is a key.
        let fuel = (reading(sent) + bytes as u64 * BYTE).min(self.extra);
        self.extra -= fuel;
        self.guest.grant(fuel)
    }

    fn invoke(&mut self, what: Call, bytes: &[u8]) -> Result<Value> {
        let reply = self.guest.call(what, bytes)?;
        // The last call has its own share, as it comes in each tick whatever was asked.
        let left = if what == Call::Keep { &mut self.values.1.clone() } else { &mut self.values.0 };
        self.receive.decode_within(&reply, left).map_err(protocol)
    }

    fn commit(&mut self, kept: Value, next: Option<(&Map<String, Value>, pack::BeginBudget)>) -> Result<()> {
        let (reads, budget) = next.unwrap_or((&self.reads, self.snapshot_budget));
        self.kept = budget.save(&kept, &self.settings, reads).map_err(restore_error)?;
        self.snapshot_budget = budget;
        self.outcome = Outcome::Ran;
        Ok(())
    }

    fn trap(&mut self, at: &str, mut error: Fault) -> Fault {
        if self.fallback() {
            return named(&self.name, error);
        }
        self.outcome = Outcome::Failed;
        self.failed |= 1;
        let mut cause = format!("{at} failed: {}; functions: {}", error.cause, self.guest.functions());
        if let Some(line) = self.guest.log().lines().next_back() {
            cause.push_str(&format!("; last log: {line}"));
        } else if self.disabled() && !self.last_log.is_empty() {
            cause.push_str(&format!("; last log: {}", self.last_log));
        }
        if self.disabled() {
            cause.push_str(&format!("; {}", off()));
            error.fix = format!("{} and reload the mod", error.fix);
        }
        error.cause = cause;
        named(&self.name, error)
    }

    /// Count this tick as a failed one, for a reason that only the game knows. What the guest has done stays done.
    pub fn fail(&mut self, mut error: Fault) -> Fault {
        if self.disabled() {
            return named(&self.name, error);
        }
        self.failed |= 1;
        if self.disabled() {
            error.cause.push_str(&format!("; {}", off()));
            error.fix = format!("{} and reload the mod", error.fix);
        }
        named(&self.name, error)
    }

    fn stopped(&self) -> Fault {
        let error = if self.disabled() {
            Fault::new(off()).fix("repair and reload the mod")
        } else if self.fallback() {
            full()
        } else {
            Fault::new("an earlier call failed in this tick").fix("use the game's own answer until the next tick")
        };
        named(&self.name, error)
    }

    /// Whether the next tick begins with a new instance, because a call has failed. That costs more than other ticks.
    pub fn starts_anew(&self) -> bool {
        self.outcome == Outcome::Failed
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

    /// Whether a question had no more room in this tick. The mod is not to blame, and the game goes on with its own
    /// value until the next tick.
    pub fn no_more_answers(&self) -> bool {
        self.outcome == Outcome::NoMoreAnswers
    }

    /// Paths that the mod has looked for since somebody asked and that were not among its reads, each once. It can
    /// have a right that stands for them, or none.
    pub fn take_missed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.missed)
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

    /// Switch it off, as too many failed ticks do.
    pub fn stop(&mut self) {
        self.failed = (1 << LAST) - 1;
    }

    /// Whether too many failed ticks have stopped this mod: 60 of the last 120.
    pub fn disabled(&self) -> bool {
        self.failed.count_ones() >= STOP
    }
}

fn off() -> String {
    format!("disabled after {STOP} failed ticks among the last {LAST}")
}

fn full() -> Fault {
    Fault::new("there are more questions in this tick than it can answer")
        .fix("ask less often, or do less for each answer. The game goes on with its own value")
}

fn texts(value: Value) -> Result<Vec<String>> {
    let Value::Array(items) = value else { return Err(protocol("expected a list of paths")) };
    let text = |item| match item {
        Value::String(text) => Ok(text),
        _ => Err(protocol("expected a path")),
    };
    items.into_iter().map(text).collect()
}

fn pair(value: Value) -> Result<[Value; 2]> {
    if let Value::Array(items) = value {
        if let Ok(pair) = items.try_into() {
            return Ok(pair);
        }
    }
    Err(protocol("expected a result and a saved value"))
}

/// Read an action as it crosses ABI 1, from a reply or from a recording.
pub fn action(value: Value) -> Result<Act> {
    let Value::Array(args) = value else { return Err(protocol("expected an action array")) };
    let mut args = args.into_iter();
    let mut next = || args.next().ok_or_else(|| protocol("missing action argument"));
    let text = |value| match value {
        Value::String(text) => Ok(text),
        _ => Err(protocol("expected a text argument")),
    };
    let position = |value| pack::check_position(&value).map(|()| value).map_err(protocol);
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
