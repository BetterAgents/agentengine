//! What the code of a mod does while the game is played, and whether it goes on from a save as it would have gone on
//! without it. If not, who is to blame.
use super::Heard;
use crate::mods::Code;
use crate::mods::api::each;
use crate::mods::bodies::NOBODY;
use crate::mods::code::{Done, Slot, is_made_by};
use crate::mods::rights::{Rights, component, holds, world_at};
use crate::mods::runner::MOST;
use crate::mods::share::Share;
use crate::mods::table::{Hold, Wish};
use crate::player::Player;
use crate::recording::{Begun, begun, unwrap};
use crate::session::Session;
use crate::{Game, blame};
use agentengine_core::{Fault, Result, Tick};
use agentengine_mods::Act;
use agentengine_reflect::{Kind, Value, brief, json};
use agentengine_sim::Replay;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// So many lines of its log are told.
const LINES: usize = 8;
/// So many ticks after the half comes the save. What a mod counts up to 60, 50 or 30 is not at its start there.
const PAST_HALF: u64 = 7;
/// In fewer ticks nothing is left to compare.
const LEAST: u64 = 60;
/// Whoever has seen nothing until then has to do something in the game.
const LONG: u64 = 6000;

/// What somebody does in the game while it is checked. It is the same with the mod, without it and after a load.
pub(super) struct Hands {
    pub seed: u64,
    pub scene: Option<String>,
    pub player: Player,
    /// Nobody does anything without one.
    pub replay: Option<Replay>,
}

impl Hands {
    pub fn none(scene: Option<&str>) -> Self {
        Self { seed: 1, scene: scene.map(str::to_owned), player: Player::default(), replay: None }
    }

    /// Those of a recording. What the game was then does not matter, only what somebody did.
    pub fn read(file: &str) -> Result<Self> {
        let named = |fault: Fault| fault.at(file.to_owned(), 0);
        let bytes = std::fs::read(file).map_err(|e| named(e.into()))?;
        let read = Replay::from_bytes(&bytes).and_then(|replay| replay.verify().map(|()| replay));
        let mut replay = read.map_err(named)?;
        let Begun::Anew(scene) = begun(&replay) else {
            let fault = Fault::new("this recording begins in the middle of a game, and the mod was not there before");
            return Err(named(fault.fix("record from the start of the game or of a scene")));
        };
        let mut player = Player::default();
        if let Some(opened) = unwrap(&replay.start) {
            player.keep(&opened.kept);
        }
        replay.hashes.clear();
        Ok(Self { seed: replay.seed, scene, player, replay: Some(replay) })
    }

    /// Without a recording the keys are not asked. With one, a game that saves and loads by itself does not do that, and
    /// so two of them can be compared up to this tick.
    pub fn hold(&mut self, until: u64) {
        self.replay.get_or_insert_default().until = Tick(until);
    }
}

/// The code of one mod, while the game is played.
pub(super) struct Watched<'a, G: Game> {
    name: &'a str,
    /// The same game from its start, with the same mods and hands.
    anew: &'a dyn Fn() -> Result<Session<G>>,
    replay: &'a Replay,
    until: u64,
    saved: u64,
    /// What it may do, for as long as it has made no use of it: the list, the right, and what that allows alone.
    unused: Vec<(&'static str, String, Rights)>,
    acts: BTreeMap<String, usize>,
    /// Answers that were another value than the one that it got.
    changed: usize,
    /// The numbers of the game at its start.
    numbers: Vec<(String, Value)>,
    /// The ticks in which it ran, and the fuel of all of them without what it gets to read everything after a start.
    called: u64,
    fuel: u64,
    /// The fuel of the dearest tick, and which one that was.
    most: (u64, u64),
    memory: usize,
    log: VecDeque<String>,
    /// The first tick in which one of the mods did something wrong or came to a limit.
    failed: Option<u64>,
    /// A game with fresh sandboxes that goes on from the save.
    other: Option<Session<G>>,
    apart: Option<Apart>,
}

/// Where the two part that get the same commands.
struct Apart {
    tick: u64,
    by: By,
    /// What each of them has there.
    both: String,
}

enum By {
    /// This mod has seen the same and wants something else.
    Act(String),
    /// This question is the same and has got another answer.
    Answer(String),
    /// The mods did the same, and the game did not.
    Game,
}

impl<'a, G: Game> Watched<'a, G> {
    pub fn new(name: &'a str, anew: &'a dyn Fn() -> Result<Session<G>>, replay: &'a Replay) -> Self {
        let until = replay.until.0;
        Self {
            name,
            anew,
            replay,
            until,
            saved: until / 2 + PAST_HALF,
            unused: Vec::new(),
            acts: BTreeMap::new(),
            changed: 0,
            numbers: Vec::new(),
            called: 0,
            fuel: 0,
            most: (0, 0),
            memory: 0,
            log: VecDeque::new(),
            failed: None,
            other: None,
            apart: None,
        }
    }

    /// Before the first tick.
    pub fn begin(&mut self, session: &Session<G>) {
        let layers = session.base().layers.as_ref();
        let own = layers.and_then(|layers| layers.active().find(|one| one.manifest.name == self.name));
        let code = own.and_then(|one| one.manifest.code.as_ref());
        let alone = code.into_iter().flat_map(each).filter_map(|(list, right, code)| {
            let rights = Rights::new(&code, &session.settings.mods, &session.state.game, session.base());
            Some((list, right.clone(), rights.ok()?))
        });
        self.unused = alone.collect();
        self.numbers = numbers(session);
        self.listen(session);
    }

    /// One tick further. Errors of the other game come to those that are `heard`.
    pub fn step(&mut self, session: &mut Session<G>, heard: &mut Heard) {
        let done = step(session);
        let tick = session.tick.0;
        self.look(session, done.as_deref());
        self.listen(session);
        if let Some(mut other) = self.other.take() {
            let theirs = step(&mut other);
            for text in wrong(&other) {
                self.failed.get_or_insert(tick);
                heard.add(tick, true, text);
            }
            let did = differs(&[done, theirs]).map(|(by, both)| Apart { tick, by, both });
            self.apart = did.or_else(|| other_state(session, &other));
            self.other = self.apart.is_none().then_some(other);
        } else if tick == self.saved && self.until >= LEAST && session.broken.is_none() && self.runs(session) {
            let other = (self.anew)().and_then(|mut other| other.load(&session.save()).map(|()| other));
            match other {
                Ok(mut other) => {
                    // A load has ended that.
                    other.follow(self.replay.clone());
                    self.apart = other_state(session, &other);
                    self.other = self.apart.is_none().then_some(other);
                }
                Err(fault) => self.apart = Some(Apart { tick, by: By::Game, both: fault.to_string() }),
            }
        }
    }

    fn runs(&self, session: &Session<G>) -> bool {
        let is_broken = |broken: &BTreeMap<String, _>| broken.contains_key(self.name);
        self.called > 0 || !session.state.mods_broken().is_some_and(is_broken)
    }

    fn look(&mut self, session: &Session<G>, done: Option<&Done>) {
        let tick = session.tick.0;
        if let Some(one) = session.state.mods_seen().into_iter().find(|one| one.name == self.name) {
            self.changed += one.changed;
            if one.called {
                self.called += 1;
                self.fuel += one.spent.own();
                self.most = self.most.max((one.spent.own(), tick));
                self.memory = self.memory.max(one.spent.memory);
            }
            for path in one.reads.into_iter().flat_map(|reads| reads.keys()) {
                self.unused.retain(|(list, _, rights)| *list != "reads" || !rights.may_read(path));
            }
        }
        let Some(done) = done else { return };
        let world = world_at(&session.state.game);
        let who = done.names.iter().position(|name| *name == self.name);
        let mut has_made = false;
        for (at, (own, act)) in done.did.acts.iter().enumerate() {
            if Some(usize::from(*own)) != who {
                continue;
            }
            // Behind one that was too much stands the act that takes it back, and nothing has changed.
            if done.did.acts.get(at + 1).is_none_or(|(next, _)| *next != NOBODY) {
                let kind = act.clone().into_value()[0].as_str().unwrap_or_default().to_owned();
                *self.acts.entry(kind).or_default() += 1;
            }
            self.unused.retain(|(_, _, rights)| rights.allow(act, world.keys()).is_err());
            if let Act::Write { path, .. } = act
                && let Some(name) = component(path, world.keys())
            {
                self.unused.retain(|(_, _, rights)| !needs(rights, name, path, world.keys()));
            }
            has_made |= matches!(act, Act::Spawn { .. });
        }
        // A prefab that the mod brings has only what the mod may write.
        if let Some((keys, made)) = world.keys().zip(session.state.game.world()).filter(|_| has_made) {
            for one in made.entities() {
                let label = made.label(one);
                for name in made.component_names(one).into_iter().filter(|_| is_made_by(self.name, &label)) {
                    let path = format!("{}/{label}/{name}", keys.join("/"));
                    self.unused.retain(|(_, _, rights)| !needs(rights, name, &path, Some(keys)));
                }
            }
        }
        for question in &done.questions {
            self.unused.retain(|(_, _, rights)| !rights.may_answer(question));
        }
    }

    /// What the log says of the mods in this tick.
    fn listen(&mut self, session: &Session<G>) {
        let tick = session.tick;
        if self.failed.is_none() && !wrong(session).is_empty() {
            self.failed = Some(tick.0);
        }
        for (_, event) in session.log(tick).iter().filter(|(_, event)| event["mod"] == self.name) {
            self.log.push_back(format!("tick {}: {}", tick.0, event["text"].as_str().unwrap_or_default()));
        }
        self.log.drain(..self.log.len().saturating_sub(LINES));
    }

    /// Whether somebody has seen that it does something.
    pub fn is_proven(&self) -> bool {
        !self.acts.is_empty() || self.changed > 0
    }

    /// Put what it did into the answer, and tell what is wrong with that and what nobody knows.
    pub fn tell(mut self, session: &Session<G>, says: &mut Value, heard: &mut Heard, unsure: &mut Vec<Fault>) {
        let (name, runs, end) = (self.name, self.runs(session), session.tick.0);
        if !runs {
            // The rest comes from that, so it helps nobody.
            self.unused.clear();
        } else if !self.is_proven() {
            unsure.extend(self.nothing_seen(session));
        }
        let mut kept = Value::Null;
        let parted = self.apart.as_ref().map_or(u64::MAX, |apart| apart.tick);
        if let Some(first) = self.failed.filter(|first| runs && *first <= parted) {
            // No save holds how often that was, and how much fuel something takes depends on the memory of the mod, which a
            // load makes anew.
            let cause = format!(
                "nobody can say whether `{name}` goes on from a save: in tick {first} a mod did something wrong or came \
                 to a limit, and no save holds that"
            );
            let fix = "repair what is told of that tick. If its fuel has ended, let it do less in a tick";
            unsure.push(Fault::new(cause).fix(fix));
        } else if let Some(apart) = self.apart.take() {
            let (is_own, fault) = apart.told(name, session);
            kept = json!({"same": false, "saved": self.saved, "tick": apart.tick});
            if is_own {
                heard.add(apart.tick, true, fault.to_string());
            } else {
                unsure.push(fault);
            }
        } else if self.other.is_some() && end >= self.until {
            kept = json!({"same": true, "saved": self.saved});
        } else if runs && end >= self.until {
            // Whoever ends earlier has told why.
            let cause = format!("nobody saw whether `{name}` goes on from a save as before");
            unsure.push(Fault::new(cause).fix(format!("play longer, such as `--ticks {}`", 10 * LEAST)));
        }
        let mean = self.fuel.checked_div(self.called).unwrap_or(0);
        let [alone, of_many] = [1, MOST].map(|mods| Share::of(mods).limits.fuel);
        let unused = self.unused.iter().map(|(list, right, _)| json!({"in": list, "right": right}));
        says["unused"] = unused.collect();
        says["acts"] = json!(self.acts);
        says["answers"] = self.changed.into();
        says["called"] = self.called.into();
        says["fuel"] =
            json!({"mean": mean, "most": self.most.0, "tick": self.most.1, "alone": alone, "of_many": of_many});
        says["memory"] = self.memory.into();
        says["log"] = json!(self.log);
        says["kept"] = kept;
    }

    /// Why it has done nothing, as far as somebody can know, and what to type.
    fn nothing_seen(&self, session: &Session<G>) -> Vec<Fault> {
        let (name, end) = (self.name, session.tick.0);
        // Nothing has happened to a number that is the same as at the start, so there the game goes on.
        let now = numbers(session);
        let script = match self.numbers.iter().find(|one| now.contains(one)) {
            Some((key, value)) => format!("hold right; until {key} != {value}"),
            None => "hold right; step 600".into(),
        };
        let play = format!("agentengine mod check {name}");
        let longer = if end < LONG { format!("play longer: `{play} --ticks {LONG}`. Or ") } else { String::new() };
        let fix = format!(
            "{longer}play to where that happens, with a script such as `{play} \"{script}\"`, or begin there with \
             `--scene NAME`"
        );
        let cause = |(list, right, _): &(&str, String, Rights)| match *list {
            "answers" => Some(format!("the game never asked `{right}`")),
            "reads" => Some(format!("there was nothing at `{right}`")),
            _ => None,
        };
        let mut causes: Vec<_> = self.unused.iter().filter_map(cause).collect();
        if causes.is_empty() {
            causes.push(format!("the code of `{name}` did nothing in {end} ticks"));
        }
        causes.into_iter().map(|cause| Fault::new(cause).fix(fix.as_str())).collect()
    }
}

impl Apart {
    /// The same for whoever writes the mod with this name, and whether that mod is to blame.
    fn told<G: Game>(&self, name: &str, session: &Session<G>) -> (bool, Fault) {
        let Self { tick, by, both } = self;
        let forgot = "did you forget to `keep` a value? A load forgets all others";
        match by {
            By::Act(own) => {
                let cause = format!("after loading `{own}` does something else in tick {tick}: {both}");
                (own == name, Fault::new(cause).fix(forgot))
            }
            By::Answer(question) => {
                // An answer goes from mod to mod, and only the last one is known.
                let may = |code: &Code| code.answers.iter().any(|own| holds(own, question));
                let layers = session.base().layers.iter().flat_map(|layers| layers.active());
                let who = layers.filter(|one| one.manifest.code.as_ref().is_some_and(may));
                let who: Vec<_> = who.map(|one| one.manifest.name.as_str()).collect();
                let cause = format!(
                    "after loading `{}` answers `{question}` otherwise in tick {tick}: {both}",
                    who.join("` or `")
                );
                (who.contains(&name), Fault::new(cause).fix(forgot))
            }
            By::Game => {
                let cause = format!(
                    "the game does not go on from its own save in tick {tick}, so nobody knows whether `{name}` keeps \
                     all from there on: {both}"
                );
                let fix = format!("whoever makes the game has to repair that first, and looks for {}", blame::UNSAVED);
                (false, Fault::new(cause).fix(fix))
            }
        }
    }
}

/// Whether a mod needs this right alone for such a component beside the one to write there: because it is heard, or
/// because somebody has to name it.
fn needs(rights: &Rights, component: &str, path: &str, world: Option<&[String]>) -> bool {
    let row = rights.known.row(component);
    let is_named = row.is_none_or(|row| matches!(row.hold, Hold::Named(_)));
    row.is_some_and(|row| row.heard) && rights.grants(&Wish::Plays, world)
        || is_named && rights.grants(&Wish::Names(path), world)
}

/// Those that stand in the state itself.
fn numbers<G: Game>(session: &Session<G>) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    session.state.game.each_part(&mut |part| {
        if part.saved && part.item.part_kind() == Kind::Leaf {
            found.push((part.key.to_owned(), part.item.to_value()));
        }
    });
    found.retain(|(_, value)| value.is_number());
    found
}

/// Returns what the mods did in the next tick.
fn step<G: Game>(session: &mut Session<G>) -> Option<Arc<Done>> {
    let slot = session.state.mods_next();
    session.step();
    session.forget_told();
    slot.as_ref().and_then(Slot::done)
}

/// What the log says in this tick that is wrong with a mod.
fn wrong<G: Game>(session: &Session<G>) -> Vec<String> {
    let layers = session.base().layers.iter().flat_map(|layers| layers.active());
    // A name alone can be a word of the game.
    let names: Vec<_> = layers.map(|one| one.manifest.name.as_str()).collect();
    let is_theirs = |text: &str| {
        let is_of = |name: &&str| text.contains(&format!("mod `{name}`")) || text.contains(&format!("mods/{name}/"));
        text.starts_with("a mod: ") || names.iter().any(is_of)
    };
    let events = session.log(session.tick).into_iter().filter(|(_, event)| event["level"] == "error");
    let texts = events.filter_map(|(_, event)| event["text"].as_str().map(str::to_owned));
    texts.filter(|text| is_theirs(text)).collect()
}

fn other_state<G: Game>(one: &Session<G>, other: &Session<G>) -> Option<Apart> {
    let is_same =
        one.hash() == other.hash() && one.tick == other.tick && one.broken.is_some() == other.broken.is_some();
    let both = || blame::told(&one.state.game, &other.state.game);
    (!is_same).then(|| Apart { tick: one.tick.0, by: By::Game, both: both() })
}

/// A mod sees the state before the tick, and the questions in it. So it is to blame only if all of that was the same. The
/// game can also ask with a value that no save has: so a question is compared before its answer.
fn differs(done: &[Option<Arc<Done>>; 2]) -> Option<(By, String)> {
    let nothing = Done::default();
    let [one, other] = done.each_ref().map(|one| one.as_deref().unwrap_or(&nothing));
    let (a, b) = (&one.did, &other.did);
    if let Some(at) = (0..a.acts.len().max(b.acts.len())).find(|at| a.acts.get(*at) != b.acts.get(*at)) {
        // They come in the order of the mods, so the first one that is missing is of the mod with the lower number.
        let who = [a, b].into_iter().filter_map(|one| Some(one.acts.get(at)?.0)).min()?;
        let names = if one.names.is_empty() { &other.names } else { &one.names };
        let act = |did: &agentengine_mods::Did| match did.acts.get(at).filter(|(own, _)| *own == who) {
            Some((_, act)) => brief(&act.clone().into_value()),
            None => "nothing more".into(),
        };
        let name = names.get(usize::from(who)).cloned().unwrap_or_default();
        return Some((By::Act(name), format!("{} and {}", act(a), act(b))));
    }
    let question = |done: &Done, at: usize| done.questions.get(at).map_or_else(String::new, ToString::to_string);
    for (at, (own, others)) in a.answers.iter().zip(&b.answers).enumerate() {
        if own.asked != others.asked {
            return Some((By::Game, format!("it asks `{}` with two values", question(one, at))));
        }
        if own.value != others.value {
            let both = format!("{} and {}", brief(&own.value), brief(&others.value));
            return Some((By::Answer(question(one, at)), both));
        }
    }
    let least = a.answers.len().min(b.answers.len());
    let more = if a.answers.len() > least { one } else { other };
    (a.answers.len() != b.answers.len()).then(|| (By::Game, format!("only one asks `{}`", question(more, least))))
}
