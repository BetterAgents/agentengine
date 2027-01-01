//! What code of mods does in a tick, and how the same tick is computed again without that code.
//!
//! At the start of a tick each act happens in its order. During the tick the game asks, and the answers come from the
//! mods. Both are written down as [`Done`]. A copy, a recording and a rewind take them from there, so no mod runs twice.
use super::bodies::{InPlay, NOBODY, Touched, tried};
use super::cells::Ground;
use super::log::Log;
use super::paid::{self, PART, Room, paid};
use super::reads;
use super::record::{self, Question};
use super::rights::{Site, world_at};
use super::runner::{Runner, refused_much};
use super::share::Share;
use super::table::{PARENT, Wish, unreached};
use crate::any::AnyGame;
use crate::base::{Base, shown};
use crate::game::{Game, Place, Sound, Told};
use crate::session::{Session, State};
use agentengine_core::{Fault, Result, Tick, Vec2, Vec3};
use agentengine_mods::{Act, Answer, Did};
use agentengine_reflect::{
    Cost, Kind, Reader, Reflect, StateHash, Value, closest, held, is_open, json, weigh, write_by,
};
use agentengine_scene::Changes;
use agentengine_sim::Replay;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem::take;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

/// So many different faults of a mod at most are told in so many ticks. One that is wrong in every tick with other words
/// would leave no place in the log for anything else.
const FAULTS: usize = 8;
const FAULT_TICKS: u64 = 64;
/// So many texts of a mod at most go into the log in that time.
const TEXTS: usize = 32;
/// A mod can fill a world, but not without an end.
const ENTITIES: usize = 100_000;
/// After so many requests that cannot be done the others of this tick are left out.
pub(super) const REFUSED: usize = 8;
/// So many bytes at most of the name that a mod gives to what it adds.
const NAME: usize = 64;
/// In a larger world nobody looks for the entity that was meant.
const SEARCHED: usize = 10_000;
/// Whoever is one of so many children is looked for among them when it goes. So many take as long as one part.
const BESIDE: usize = 128;
/// Whoever writes a mod hears more than somebody who plays with it. To look for a name that was meant takes its time.
pub(super) const FOR_AUTHORS: bool = cfg!(not(feature = "packaged"));
/// So many bytes of what a mod says are shown at once.
const WORDS: usize = 1024;

/// Whether the game can read this value. What that makes beyond its text goes from the parts that are left.
pub(crate) type Fits<'a> = &'a dyn Fn(&Value, &mut usize) -> Result<()>;

/// The mods that run beside a game. Only the session that somebody plays has them, and never a copy of it.
pub(crate) trait Live: Send {
    /// What they do at the start of a tick, each act with the number of its mod. The rights are checked already.
    fn tick(&mut self, tick: Tick, game: &dyn AnyGame, base: &Base) -> Vec<(u8, Act)>;
    /// This tick counts as a failed one of this mod.
    fn fail(&mut self, _who: u8, _fault: Fault) {}
    /// What became of each of them in the last tick, for whoever writes one.
    #[cfg(not(feature = "packaged"))]
    fn seen(&self) -> Vec<Seen<'_>> {
        Vec::new()
    }
    /// What went wrong since somebody asked for it.
    fn wrong(&mut self) -> Vec<Wrong> {
        Vec::new()
    }
    /// The lines that they have written into their logs since somebody asked, for whoever writes a mod.
    fn said(&mut self) -> Vec<(u8, String)> {
        Vec::new()
    }
    /// Whose code does not run, and why. None of them is there if the player has only not allowed it.
    fn broken(&self) -> Option<&BTreeMap<String, Broken>> {
        None
    }
    /// Their files are new, and the state is the same.
    fn reload(&mut self, _next: Runner) {}
    /// The game has worked so long on what this one wants.
    fn took(&mut self, _who: u8, _time: Duration) {}
    /// A player waits for the next tick, so one that takes too long may be switched off.
    fn watch(&mut self) {}
    /// Whether they take too long, once a tick, and whether one is off for that.
    fn slow(&mut self) -> Option<(Fault, bool)> {
        None
    }
    /// By how many parts the state may still grow by what this one wants. An act can take it below 0.
    fn store(&self, _who: u8) -> i64 {
        i64::MAX
    }
    /// What this one has written or made had so many parts, and now it has so many.
    fn grew(&mut self, _who: u8, _what: Grown) {}
    /// How many bodies each may still bring into play, before the next `tick`.
    fn leaves(&mut self, _bodies: Vec<usize>) {}
    /// What each of them may cost.
    fn share(&self) -> Share {
        Share::of(1)
    }
    /// Whether this one may, which nobody can tell from its act alone.
    fn grants(&self, _who: u8, _wish: &Wish<'_>) -> bool {
        true
    }
    /// Whether one of them has the right to answer this question. It stays so from the end of a `tick` to the next one.
    fn answers(&mut self, name: &str) -> bool;
    /// What they make of the value, one after the other. `fits` says whether the game can read what one has made of it.
    fn answer(&mut self, tick: Tick, name: &str, asked: &Value, fits: Fits<'_>) -> Value;
    /// What they want to keep after a tick. One that has kept the same before can be left out.
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)>;
    /// The game goes on from another state. This is what each had kept there, by its name.
    fn restore(&mut self, keeps: &Keeps);
}

/// How long this work of a mod has taken. In a test of this crate it takes no time, so that none depends on how busy the
/// computer is. One about slow mods gives the times itself, with [`Live::took`].
pub(super) fn lasted(began: Instant) -> Duration {
    if cfg!(test) { Duration::ZERO } else { began.elapsed() }
}

/// What became of a mod in a tick.
#[cfg(not(feature = "packaged"))]
pub(crate) struct Seen<'a> {
    pub name: &'a str,
    /// It ran, or it was asked something.
    pub called: bool,
    /// Nothing if it was not called.
    pub spent: agentengine_mods::Spent,
    /// What it has read last.
    pub reads: Option<&'a agentengine_reflect::Map<String, Value>>,
    /// So many of its answers were another value than the one that it got.
    pub changed: usize,
}

/// Why the code of a mod does not run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Broken {
    pub why: String,
    /// Which code that is. Empty if it could not be read.
    pub digest: String,
}

/// Something is wrong with a mod.
pub(crate) struct Wrong {
    /// Its number.
    pub who: u8,
    pub fault: Fault,
    /// It does not run any more, which somebody has to know.
    pub last: bool,
}

pub(crate) type Names = Arc<[String]>;
/// What each mod keeps, by its name.
pub(crate) type Keeps = BTreeMap<String, Arc<[u8]>>;

/// The work of the mods in one tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Done {
    /// Whose numbers are in it.
    pub names: Names,
    pub did: Did,
    /// What each answer is an answer to. A file has only the hashes.
    pub questions: Vec<Question>,
    /// Questions that are answered from a tick on, or from then on no more.
    pub turns: Vec<(Question, u64)>,
}

/// Where the work of a tick will be when that has been computed. Whoever notes the hands before a tick holds it.
#[derive(Clone, Debug, Default)]
pub struct Slot(Arc<OnceLock<Arc<Done>>>);

impl Slot {
    /// Nothing before the tick is computed, and nothing if mods did nothing in it.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn done(&self) -> Option<Arc<Done>> {
        self.0.get().cloned()
    }
}

/// The work of all ticks of a recording.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Table {
    /// Up to this tick no mod runs.
    pub until: u64,
    pub ticks: BTreeMap<u64, Arc<Done>>,
}

/// What goes along with every copy of the state. It is not a part of its hash.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Memory {
    pub keeps: Keeps,
    /// Which questions mods answer: from the first tick, no more from the second, again from the third and so on.
    /// Nothing stands there for one that the game has asked and no mod has answered.
    pub asks: BTreeMap<Question, Vec<u64>>,
    /// A recording is played.
    pub table: Option<Arc<Table>>,
    pub bodies: InPlay,
}

impl Memory {
    /// What a saved game has of it.
    pub fn saved(keeps: Option<&Value>, bodies: Option<&Value>) -> Result<Self> {
        let keeps = keeps.map(record::read_keeps).transpose()?.unwrap_or_default();
        Ok(Self { keeps, bodies: bodies.map(InPlay::read).transpose()?.unwrap_or_default(), ..Self::default() })
    }
    /// The start of a recording with what the mods keep.
    pub fn start(&self, start: Vec<u8>) -> Vec<u8> {
        if self.keeps.is_empty() && self.bodies.is_empty() { start } else { record::start(&start, self) }
    }
    fn answers(&self, name: &str, tick: u64) -> bool {
        self.asks.get(name).is_some_and(|turns| turns.partition_point(|at| *at <= tick) % 2 == 1)
    }
    /// What mods did has to end with the recording. Otherwise they would go on acting in the game that follows, or act
    /// in the middle of the recording.
    pub fn check_end(&self, until: Tick) -> Result<()> {
        match &self.table {
            Some(table) if table.until != until.0 => {
                let cause = format!("the recording ends at tick {}, and what the mods did at {}", until.0, table.until);
                Err(Fault::new(cause).fix("use the file as it was written"))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Default)]
struct Work {
    tick: u64,
    slot: Slot,
    done: Done,
    /// It comes from a recording or from the hands of another run.
    played: bool,
    left: VecDeque<Answer>,
    keeps: Vec<(u8, Vec<u8>)>,
    /// Commands of mods that the step still has to get.
    sent: Vec<Value>,
}

/// Mods in the state of a game. There is none without them.
#[derive(Default)]
pub(crate) struct Code {
    memory: Memory,
    live: Option<(Names, Box<dyn Live>)>,
    /// The mods have not seen what `memory` keeps.
    stale: bool,
    /// Since which tick they run without a break.
    since: Option<u64>,
    /// The work for the next tick, taken from another run.
    given: Option<Slot>,
    /// For the next tick.
    slot: Slot,
    /// While a tick is computed.
    work: Option<Work>,
    last: Option<Arc<Done>>,
    log: Log,
    /// How many questions of the recording that is played had no answer.
    unanswered: u64,
    heard: Heard,
    /// A mod has sent a command in the last tick.
    sent: bool,
    /// Parts and entities that each mod had left in the last tick, its mistakes, and its acts up to the last of them.
    #[cfg(test)]
    pub(super) left: Vec<[usize; 4]>,
}

/// The faults of each mod that were told in the last ticks.
#[derive(Default)]
struct Heard {
    window: u64,
    of: BTreeMap<String, BTreeSet<String>>,
    /// How many texts of each.
    said: BTreeMap<String, usize>,
}

impl Heard {
    fn turn(&mut self, tick: u64) {
        if self.window != tick / FAULT_TICKS {
            *self = Self { window: tick / FAULT_TICKS, ..Self::default() };
        }
    }
    /// Whether nothing was told of this mod in these ticks.
    fn is_quiet(&mut self, tick: u64, who: &str) -> bool {
        self.turn(tick);
        self.of.get(who).is_none_or(BTreeSet::is_empty)
    }
    /// What a mod writes into the log. One that writes in every tick would leave no place there either.
    fn say(&mut self, tick: u64, who: &str, text: &str, told: &mut Told) {
        self.turn(tick);
        let said = self.said.entry(who.to_owned()).or_default();
        *said += 1;
        if *said <= TEXTS {
            told.log.push(json!({"level": "info", "text": words(text), "mod": words(who)}));
        } else {
            let fault = Fault::new(format!("it writes more than {TEXTS} texts in {FAULT_TICKS} ticks into the log"));
            self.tell(tick, who, fault.fix("write what has changed, and not how it is"), told);
        }
    }
    fn wrong(&mut self, tick: u64, names: &[String], all: Vec<Wrong>, told: &mut Told) {
        for Wrong { who, fault, last } in all {
            let name = names.get(usize::from(who)).map_or("", String::as_str);
            if last {
                self.of.remove(name);
            }
            self.tell(tick, name, fault, told);
        }
    }
    fn tell(&mut self, tick: u64, who: &str, fault: Fault, told: &mut Told) {
        self.turn(tick);
        let known = self.of.entry(who.to_owned()).or_default();
        let who = if who.is_empty() { "a mod".to_owned() } else { format!("mod `{who}`") };
        let mut fault = Fault { cause: words(&format!("{who}: {}", fault.cause)), fix: words(&fault.fix), ..fault };
        match known.len() {
            _ if known.contains(&fault.cause) => return,
            ..FAULTS => {}
            FAULTS => {
                fault =
                    Fault::new(format!("{who} has done more that is wrong")).fix("repair what was told before this");
            }
            _ => return,
        }
        known.insert(fault.cause.clone());
        told.faults.push(shown(fault));
    }
}

/// What a mod says, as somebody can read it.
fn words(text: &str) -> String {
    let end = text.floor_char_boundary(WORDS);
    let short = agentengine_assets::shown(&text[..end]);
    if end < text.len() { short + ".." } else { short }
}

impl Code {
    /// What is left in the store of a mod.
    #[cfg(test)]
    pub fn left(&self, who: u8) -> i64 {
        self.live.as_ref().map_or(0, |(_, live)| live.store(who))
    }
    /// Do what comes before the step of the game.
    fn begin(&mut self, tick: Tick, game: &mut dyn AnyGame, base: &Base, told: &mut Told) {
        if self.memory.table.as_ref().is_some_and(|table| table.until < tick.0) {
            self.memory.table = None;
        }
        let (given, table) = (self.given.take(), &self.memory.table);
        let played = given.is_some() || table.is_some();
        // Hands from a tick that nobody has computed have nothing in their slot.
        let recorded = given.and_then(|slot| slot.0.get().cloned());
        let recorded = recorded.or_else(|| table.as_ref()?.ticks.get(&tick.0).cloned());
        self.sent = false;
        let mut work = Work { tick: tick.0, slot: self.slot.clone(), played, ..Work::default() };
        let mut acts = Vec::new();
        if let Some(done) = recorded {
            work.done.names = done.names.clone();
            let Did { acts: all, answers, keeps } = done.did.clone();
            (acts, work.left, work.keeps) = (all, answers.into(), keeps);
            work.done.turns.clone_from(&done.turns);
            for (question, at) in &done.turns {
                self.memory.asks.entry(question.clone()).or_default().push(*at);
            }
        } else if let Some((names, _)) = self.live.as_ref().filter(|_| !played) {
            work.done.names = names.clone();
        }
        // From here on a panic leaves behind what was done before it.
        let work = self.work.insert(work);
        self.stale |= played;
        // Where the world is, once somebody writes.
        let mut site = None;
        let most = base.layers.as_ref().map_or_else(crate::Mods::off, |layers| layers.permissions).bodies;
        // It is looked for before the first act that can bring a body into play.
        let mut ground: Option<Ground> = None;
        if !self.memory.bodies.is_empty() {
            let site = site.get_or_insert_with(|| world_at(game));
            in_world(game, site, &mut |world| {
                self.memory.bodies.refresh(world, base, ground.insert(Ground::of(world, base)));
            });
        }
        if let Some((names, live)) = self.live.as_mut().filter(|_| !played) {
            if take(&mut self.stale) {
                live.restore(&self.memory.keeps);
            }
            let names: &[String] = names;
            live.leaves(names.iter().map(|name| self.memory.bodies.left(name, names, most)).collect());
            acts = live.tick(tick, game, base);
            self.heard.wrong(tick.0, &work.done.names, live.wrong(), told);
        }
        let mut live = self.live.as_mut().filter(|_| !played);
        self.since = live.as_ref().map(|_| self.since.unwrap_or(tick.0));
        let share = live.as_ref().map_or_else(|| Share::of(1), |(_, live)| live.share());
        if !played {
            for (question, turns) in &mut self.memory.asks {
                if live.as_mut().is_some_and(|(_, live)| live.answers(question)) != is_on(turns) {
                    turns.push(tick.0);
                    work.done.turns.push((question.clone(), tick.0));
                }
            }
        }
        let mut spent = Vec::new();
        spent.resize_with(work.done.names.len(), || Spent::new(&share));
        for (who, act) in acts {
            let began = Instant::now();
            let name = work.done.names.get(usize::from(who)).map_or("", String::as_str);
            // What is in a recording was checked before it came there.
            let mut spent = spent.get_mut(usize::from(who)).filter(|_| !played);
            if played && name.is_empty() {
                // The act before this one was too much, and this has undone it.
                let site = site.get_or_insert_with(|| world_at(game));
                if undone(act, game, base, told, site).is_ok_and(|counted| counted) {
                    self.memory.bodies.untouch(ground.get_or_insert_default());
                }
                continue;
            }
            let removes = matches!(act, Act::Remove { .. });
            let mut touched = None;
            if let Act::Write { .. } = act {
                touched = Touched::by(&act, game, site.get_or_insert_with(|| world_at(game)));
            }
            let counts = matches!(act, Act::Spawn { .. }) || touched.as_ref().is_some_and(|touched| touched.row.counts);
            if counts && ground.is_none() {
                let site = site.get_or_insert_with(|| world_at(game));
                in_world(game, site, &mut |world| ground = Some(Ground::of(world, base)));
            }
            let live = self.live.as_ref().map(|(_, live)| live).filter(|_| !played);
            let mut asks = |wish: Wish<'_>| {
                let is_own = matches!(wish, Wish::Reaches { label, .. } if is_made_by(name, label));
                is_own || live.is_some_and(|live| live.grants(who, &wish))
            };
            let mut undo = None;
            let right = match &mut spent {
                Some(spent) if spent.refused == REFUSED => continue,
                Some(spent) => {
                    #[cfg(test)]
                    {
                        spent.acts += 1;
                    }
                    let advise = FOR_AUTHORS && self.heard.is_quiet(tick.0, name);
                    let store = self.live.as_ref().map_or(0, |(_, live)| live.store(who));
                    let mut right = spent.check(&act, game, base, &mut site, store, advise, touched.as_ref());
                    let site = site.get_or_insert_with(|| world_at(game));
                    if let (Some(touched), Ok(_)) = (&mut touched, &right) {
                        let mut may = Ok(());
                        in_world(game, site, &mut |world| {
                            may = touched.may(world, &mut asks);
                            undo = touched.row.is_watched().then(|| touched.undo(world));
                        });
                        right = may.and(right);
                    }
                    if let (Act::Spawn { prefab, name: called, at: there }, Ok(_), Some(world)) =
                        (&act, &right, game.world())
                    {
                        let at = (world, site.keys().unwrap_or_default());
                        let known = (base, &self.memory.bodies, ground.get_or_insert_default());
                        let count = place(world, base, prefab, there)
                            .and_then(|place| tried((prefab, &own_name(name, called), place), at, known, &mut asks));
                        right = count.and_then(|count| {
                            spent.parts = spent.parts.saturating_sub(count.parts());
                            let room = self.memory.bodies.has_room(count, name, &work.done.names, most);
                            room.map(|()| None).or_else(|fault| spent.is_full(fault))
                        });
                    }
                    right
                }
                None => Ok(None),
            };
            let mut free = usize::MAX;
            let (left, room) =
                spent.as_deref_mut().map_or((&mut free, Room::ALL), |spent| (&mut spent.parts, spent.room));
            let (mut done, reader) = paid(base, left, room, |reader| {
                let written = right?;
                work.done.did.acts.push((who, act.clone()));
                let made = match act {
                    Act::Tell(text) => {
                        self.heard.say(tick.0, name, &text, told);
                        None
                    }
                    act => apply(act, name, game, base, reader, told, &mut work.sent)?,
                };
                Ok((written, made))
            });
            if let Some(spent) = spent.as_mut().filter(|_| reader.lacks_room()) {
                // It has changed nothing, and whoever computes the tick again does not know how much room there was.
                work.done.did.acts.pop();
                if spent.is_short && reader.made() == 0 {
                    spent.full = Some(full());
                }
            }
            let made = done.as_ref().ok().and_then(|(_, made)| *made);
            // What a write says about a name must not tell whether somebody has it.
            if let (Some(touched), Err(fault)) = (&touched, &mut done as &mut Result<_>)
                && fault.cause.contains("expected an entity")
            {
                *fault = unreached(touched.row);
            }
            let written = touched.filter(|_| done.is_ok());
            let changed = made.or(written.as_ref().filter(|touched| touched.row.counts).map(|touched| touched.one));
            if changed.is_some() || removes && !self.memory.bodies.is_empty() {
                let (bodies, ground) = (&mut self.memory.bodies, ground.get_or_insert_default());
                let mut looked = 0;
                in_world(game, site.get_or_insert_with(|| world_at(game)), &mut |world| match changed {
                    Some(one) => looked = bodies.touch(name, one, world, base, ground),
                    None => {
                        bodies.sweep(world);
                        ground.sweep(world);
                    }
                });
                if let Some(spent) = &mut spent {
                    spent.parts = spent.parts.saturating_sub(looked);
                }
            }
            // A prefab was tried before.
            if let (Some(spent), Some(touched), Some(undo)) = (&mut spent, written, undo) {
                let site = site.get_or_insert_with(|| world_at(game));
                let mut right = Ok(());
                in_world(game, site, &mut |world| right = touched.is_right(world, &undo, &mut asks));
                let is_right = right.is_ok();
                if touched.row.counts {
                    right = right.and_then(|()| self.memory.bodies.check(name, &work.done.names, most));
                }
                if let Err(fault) = right {
                    work.done.did.acts.push((NOBODY, undo.clone()));
                    match undone(undo, game, base, told, site) {
                        Ok(true) => self.memory.bodies.untouch(ground.get_or_insert_default()),
                        Ok(false) => {}
                        Err(fault) => {
                            self.heard.tell(tick.0, name, fault, told);
                            // A mod that has more than its rights does nothing more.
                            if !is_right {
                                spent.refused = REFUSED - 1;
                            }
                        }
                    }
                    // To have no room is no mistake of the mod.
                    spent.full = is_right.then(|| fault.clone());
                    done = Err(fault);
                }
            }
            if let Some((_, live)) = self.live.as_mut().filter(|_| !played) {
                if let Ok((written, made)) = &done {
                    if let (Some(written), Some(spent)) = (written, &mut spent) {
                        let now = held(game, &written.path);
                        // What was not there when the parts of the act were counted, nor made by the reader.
                        let known = written.before + reader.made() / PART;
                        spent.parts = spent.parts.saturating_sub(now.saturating_sub(known));
                        live.grew(who, Grown { now, ..written.clone() });
                    }
                    let world = game.world().filter(|_| made.is_some());
                    let mut all = Vec::from_iter(*made);
                    while let (Some(world), Some(one)) = (world, all.pop()) {
                        all.extend(world.children(one));
                        let now = held(world, &world.label(one)) + ENTITY;
                        live.grew(who, Grown { at: Some(one), now, ..Grown::default() });
                    }
                }
                live.took(who, lasted(began));
            }
            let Err(fault) = done else { continue };
            // It has done nothing wrong now, so this does not count as a mistake.
            let full = spent.as_mut().and_then(|spent| spent.full.take());
            let is_full = full.is_some();
            self.heard.tell(tick.0, name, full.unwrap_or(fault), told);
            let Some(spent) = spent.filter(|_| !is_full) else { continue };
            spent.refused += 1;
            if let Some((names, live)) = self.live.as_mut().filter(|_| spent.refused == REFUSED) {
                live.fail(who, refused_much());
                self.heard.wrong(tick.0, names, live.wrong(), told);
            }
        }
        #[cfg(test)]
        {
            self.left = spent.iter().map(|one| [one.parts, one.entities, one.refused, one.acts]).collect();
        }
    }

    pub fn ask<T: Reflect>(&mut self, name: &str, asked: T, base: &Base, told: &mut Told) -> T {
        let Some(work) = &mut self.work else { return asked };
        let mut live = self.live.as_mut().filter(|_| !work.played);
        if let Some((_, live)) = &mut live {
            let on = live.answers(name);
            if !self.memory.asks.contains_key(name) {
                let (question, since) = (Question::from(name), self.since.filter(|_| on));
                work.done.turns.extend(since.map(|since| (question.clone(), since)));
                self.memory.asks.insert(question, Vec::from_iter(since));
            }
            if !on {
                return asked;
            }
        }
        let known = self.memory.answers(name, work.tick);
        if live.is_none() && !(work.played && (known || !work.left.is_empty())) {
            return asked;
        }
        let hash = question(name, &asked);
        let own = asked.to_save();
        let value = match live {
            Some((names, live)) => {
                let most = live.share().limits.answer / PART;
                let room = Room { make: most, advise: false };
                let fits = |value: &Value, left: &mut usize| paid::value::<T>(value, base, left, room).map(drop);
                let answer = live.answer(Tick(work.tick), name, &own, &fits);
                self.heard.wrong(work.tick, names, live.wrong(), told);
                answer
            }
            None => match work.left.iter().position(|answer| answer.asked == hash) {
                Some(at) => work.left.remove(at).map_or(Value::Null, |answer| answer.value),
                None if known => {
                    self.unanswered += 1;
                    own.clone()
                }
                None => return asked,
            },
        };
        // The value of the game itself stands as it is, also where JSON has no word for it.
        let (answer, value) = match (value != own).then(|| read::<T>(&value, base)) {
            Some(Ok(answer)) => (answer, value),
            Some(Err(fault)) => {
                let fault = Fault { cause: format!("its answer to `{name}`: {}", fault.cause), ..fault };
                self.heard.tell(work.tick, "", fault, told);
                (asked, own)
            }
            None => (asked, own),
        };
        work.done.did.answers.push(Answer { asked: hash, value });
        let question = self.memory.asks.get_key_value(name);
        work.done.questions.push(question.map_or_else(|| name.into(), |(question, _)| question.clone()));
        answer
    }

    /// The tick is computed, or it broke. What mods keep comes only from a whole one.
    fn end(&mut self, tick: Tick, whole: bool, told: &mut Told) {
        self.last = None;
        // Another tick must not fill the slot of one that broke before its start.
        self.slot = Slot::default();
        if !whole {
            self.log.broke();
        }
        let Some(Work { slot, mut done, played, keeps, .. }) = self.work.take() else { return };
        if whole {
            let keeps = match &mut self.live {
                Some((names, live)) if !played => {
                    let keeps = live.keeps();
                    // In a build for development everything takes longer.
                    let slow = live.slow().filter(|(_, is_off)| *is_off || !cfg!(debug_assertions));
                    told.warnings.extend(slow.map(|(fault, _)| fault));
                    self.heard.wrong(tick.0, names, live.wrong(), told);
                    for (who, line) in live.said() {
                        let name = names.get(usize::from(who)).map_or("", String::as_str);
                        self.heard.say(tick.0, name, &line, told);
                    }
                    keeps
                }
                _ => keeps,
            };
            for (who, bytes) in keeps {
                let Some(name) = done.names.get(usize::from(who)) else { continue };
                if self.memory.keeps.get(name).is_none_or(|before| **before != *bytes) {
                    self.memory.keeps.insert(name.clone(), bytes.as_slice().into());
                    done.did.keeps.push((who, bytes));
                }
            }
            if self.unanswered > 0 && self.memory.table.as_ref().is_some_and(|table| table.until == tick.0) {
                let cause = format!("{} questions to mods had no recorded answer", self.unanswered);
                let fix = "the game went on with its own values; play it anew with the mods to hear their answers";
                told.warnings.push(Fault::new(cause).fix(fix));
            }
        }
        if done.did != Did::default() || !done.turns.is_empty() {
            let done = Arc::new(done);
            // Nobody else fills it.
            _ = slot.0.set(done.clone());
            self.last = Some(done);
        }
    }
}

/// What the acts of one mod may still cost in a tick. The time that they take is that of the game and not of the mod.
struct Spent {
    parts: usize,
    entities: usize,
    refused: usize,
    #[cfg(test)]
    acts: usize,
    /// What the act that comes now may make beyond its text.
    room: Room,
    /// The store has less room than the tick, so it is the one that is full.
    is_short: bool,
    /// Why there is no room for more. That is no mistake of the mod.
    full: Option<Fault>,
}

/// Deeper in a tree of entities a mod hangs nothing. Whoever asks where an entity is goes the whole way up.
const HANGS: usize = 64;
/// With so much less than nothing in its store a mod may only remove and empty. A value can become more than its text says,
/// and otherwise that would have no end.
const OWED: i64 = -8192;

/// A part of the state that a mod has written, and how many parts it had and has, see [`held`].
#[derive(Clone, Default)]
pub(crate) struct Grown {
    pub at: Option<Entity>,
    /// Empty for a new entity.
    pub path: String,
    pub before: usize,
    pub now: usize,
}
/// A place for an entity counts as so many parts. With that all mods together can take about 60,000 of [`ENTITIES`], and
/// the game keeps the others.
pub(super) const ENTITY: usize = 64;

/// So many parts has this value at least when it is in the state.
fn parts(value: &Value) -> usize {
    1 + match value {
        Value::Array(all) => all.iter().map(parts).sum(),
        Value::Object(all) => all.iter().map(|(key, one)| key.len() / PART + parts(one)).sum(),
        Value::String(text) => text.len() / PART,
        _ => 0,
    }
}

fn full() -> Fault {
    Fault::new("it has added so much to the state that it may add nothing more for now")
        .fix("remove what it has added and nobody needs, and make its texts and lists shorter")
}

impl Spent {
    fn new(share: &Share) -> Self {
        Self {
            parts: share.changed,
            entities: share.entities,
            refused: 0,
            #[cfg(test)]
            acts: 0,
            room: Room::ALL,
            is_short: false,
            full: None,
        }
    }

    /// Whether this can be done, before anything of it is done. `advise` says what was meant instead.
    #[expect(clippy::too_many_arguments, reason = "each is another part of the tick")]
    fn check(
        &mut self,
        act: &Act,
        game: &mut dyn AnyGame,
        base: &Base,
        site: &mut Option<Site>,
        store: i64,
        advise: bool,
        touched: Option<&Touched>,
    ) -> Result<Option<Grown>> {
        self.room = Room::ALL;
        match act {
            Act::Send(command) => {
                let read = |reader: &mut Reader| game.check_command(command, reader);
                let (held, reader) = paid(base, &mut self.parts, Room::ALL, read);
                self.parts = self.parts.saturating_sub(held?.saturating_sub(reader.made() / PART));
                self.has_parts()?;
            }
            Act::Write { path, value } => {
                let site = site.get_or_insert_with(|| world_at(game));
                let written = self.write(path.trim_matches('/'), value, game, site, advise)?;
                let size = parts(value);
                if store <= 0 && size > held(game, path) || store < OWED && size > 1 {
                    return self.is_full(full());
                }
                if let Some(touched) = touched {
                    // All of it is written again if it has to be undone.
                    let mut left = self.parts;
                    weigh(game, &written.path, Cost::Show, &mut left);
                    in_world(game, site, &mut |world| touched.look(world, &mut left));
                    self.parts = left;
                    self.has_parts()?;
                }
                let store = usize::try_from(store).unwrap_or(0);
                (self.room, self.is_short) = (Room { make: store, advise }, store < self.parts);
                return Ok(Some(written));
            }
            Act::Spawn { prefab, .. } => {
                if store <= 0 {
                    return self.is_full(full());
                }
                let world = world(game)?;
                // Whoever makes it says what is wrong with it.
                let count = base.scenes.entities_of(world.types(), prefab, &mut self.parts).unwrap_or(0);
                if world.len() + count > ENTITIES {
                    let fault = Fault::new(format!("there are {} entities, and mods may not add more", world.len()));
                    return Err(fault.fix("remove those that nobody needs"));
                }
                self.moves(count)?;
                self.has_parts()?;
            }
            Act::Remove { entity } => {
                let world = world(game)?;
                let found = called(world, entity).ok_or_else(|| missing(world, entity, advise))?;
                let mut count = 0;
                let mut all = vec![found];
                while let Some(one) = all.pop().filter(|_| count <= self.entities) {
                    count += 1;
                    all.extend(world.children(one));
                }
                let beside = world.parent(found).map_or(0, |parent| world.children(parent).len());
                self.parts = self.parts.saturating_sub(beside / BESIDE);
                self.moves(count)?;
                self.has_parts()?;
            }
            Act::Play { sound, .. } if !base.library.plays(sound) => {
                let fault = Fault::new(format!("there is no sound `{sound}`"));
                return Err(fault.fix("name a file with a sound, or put one there"));
            }
            Act::Play { .. } | Act::Tell(_) => {}
        }
        Ok(None)
    }

    fn is_full(&mut self, fault: Fault) -> Result<Option<Grown>> {
        self.full = Some(fault.clone());
        Err(fault)
    }

    fn moves(&mut self, count: usize) -> Result<()> {
        self.entities = self.entities.checked_sub(count).ok_or_else(|| {
            Fault::new(format!("it adds or removes more than {} entities in this tick", self.entities))
                .fix("do it over several ticks")
        })?;
        Ok(())
    }

    fn write(&mut self, path: &str, value: &Value, game: &dyn AnyGame, site: &Site, advise: bool) -> Result<Grown> {
        // Nothing at all is the whole state.
        let keys: Vec<&str> = path.split('/').filter(|_| !path.is_empty()).collect();
        site.check()?;
        is_open(game, path)?;
        let place = site.keys().filter(|own| keys.len() > own.len() + 1 && own.iter().eq(&keys[..own.len()]));
        // A component is copied before one of its parts is changed.
        let mut left = self.parts;
        let (at, whole) = match place {
            // The rights know only the world of the game. Nobody has checked a path into another one.
            None if has_world(game, &keys, &mut left) => {
                let fault = Fault::new(format!("`{path}` is, has or lies in a world"));
                return Err(fault.fix("write into a component of the world of the game"));
            }
            None => (None, path.len()),
            Some(own) => {
                let (name, mut found) = (keys[own.len()], Err(Fault::new("the world of the game is gone")));
                reads::at(game, own, &mut |world| {
                    found = called(world, name).ok_or_else(|| missing(world, name, advise));
                    if let (Ok(one), "parent") = (&found, keys[own.len() + 1])
                        && let Err(fault) = self.hangs(world, *one, value)
                    {
                        found = Err(fault);
                    }
                });
                (Some(found?), keys[..own.len() + 2].iter().map(|key| key.len() + 1).sum::<usize>() - 1)
            }
        };
        let (mut copied, mut shown) = (self.parts, self.parts);
        weigh(game, &path[..whole], Cost::Copy, &mut copied);
        // What is there is noted before, to put it back after a mistake.
        weigh(game, path, Cost::Show, &mut shown);
        self.parts = copied.min(shown);
        self.has_parts()?;
        Ok(Grown { at, path: path[..whole].to_owned(), before: held(game, &path[..whole]), now: 0 })
    }

    /// To move an entity takes a look at those beside it, at all below it and at the way up from its new place.
    fn hangs(&mut self, world: &World, one: Entity, value: &Value) -> Result<()> {
        let parent = match value.as_str() {
            // Nobody hears whether somebody has this name.
            Some(name) => Some(called(world, name).ok_or_else(|| unreached(&PARENT))?),
            None => None,
        };
        let beside = |parent: Option<Entity>| parent.map_or(0, |parent| world.children(parent).len()) / BESIDE;
        self.parts = self.parts.saturating_sub(beside(world.parent(one)) + beside(parent));
        let deep = std::iter::successors(parent, |above| world.parent(*above)).take(HANGS + 1).count();
        let mut below = vec![(one, deep)];
        while let Some((one, deep)) = below.pop().filter(|_| parent.is_some()) {
            self.parts = self.parts.saturating_sub(1);
            self.has_parts()?;
            if deep > HANGS {
                let fault = Fault::new(format!("an entity would hang more than {HANGS} below each other"));
                return Err(fault.fix("hang it on one farther up"));
            }
            let children = world.children(one);
            if children.len() > self.parts {
                self.parts = 0;
                return self.has_parts();
            }
            below.extend(children.iter().map(|child| (*child, deep + 1)));
        }
        Ok(())
    }

    fn has_parts(&self) -> Result<()> {
        if self.parts > 0 {
            return Ok(());
        }
        let fault = Fault::new("it changes parts of the state that are too large for one tick");
        Err(fault.fix("write less often, or name a smaller part"))
    }
}

/// Whether there is a world on this way or below its end. Each part there takes one from `left`, down to 0.
fn has_world(item: &dyn Reflect, keys: &[&str], left: &mut usize) -> bool {
    if item.as_any().is_some_and(|any| any.is::<World>()) {
        return true;
    }
    let mut found = false;
    if let Some((key, rest)) = keys.split_first() {
        item.with_part(key, &mut |part| found = has_world(part, rest, left));
        return found;
    }
    *left = left.saturating_sub(1);
    if item.part_kind() != Kind::Leaf {
        item.each_part(&mut |part| found = found || *left > 0 && has_world(part.item, &[], left));
    }
    found
}

/// The world to which the paths of a write lead.
fn in_world(game: &dyn AnyGame, site: &Site, look: &mut dyn FnMut(&World)) {
    if let Some(own) = site.keys() {
        reads::at(game, own, look);
    }
}

/// The entity that a mod means. Its rights were compared with this name, so one with a name has no other one for it.
pub(super) fn called(world: &World, name: &str) -> Option<Entity> {
    world.find(name).filter(|found| world.label(*found) == name)
}

/// `advise` looks for the one that was meant.
fn missing(world: &World, name: &str, advise: bool) -> Fault {
    let fault = Fault::new(format!("there is no entity `{name}`"));
    if !advise || world.len() > SEARCHED {
        return fault;
    }
    let names: Vec<String> = world.entities().map(|one| world.label(one)).collect();
    fault.fix(closest(name, names.iter().map(String::as_str)))
}

/// Whether the last of these turns was on.
fn is_on(turns: &[u64]) -> bool {
    turns.len() % 2 == 1
}

/// The same question in the same tick has the same number. Then the order tells them apart.
fn question(name: &str, asked: &dyn Reflect) -> u64 {
    let mut hash = StateHash::new();
    hash.bytes(name.as_bytes());
    asked.hash_state(&mut hash);
    hash.finish()
}

/// For what was read and paid before.
fn read<T: Reflect>(value: &Value, base: &Base) -> Result<T> {
    let mut left = usize::MAX;
    paid::value(value, base, &mut left, Room::ALL)
}

/// What a mod adds is called after it, so it never takes a name that the game has or looks for.
fn own_name(who: &str, name: &str) -> String {
    let seen: String = name.chars().filter(|c| !agentengine_assets::hidden(*c)).collect();
    let short = &seen[..seen.floor_char_boundary(NAME)];
    if short.is_empty() { String::new() } else { format!("{who}:{short}") }
}

/// Whether this is a name that [`own_name`] gives.
pub(super) fn is_made_by(who: &str, label: &str) -> bool {
    label.strip_prefix(who).is_some_and(|rest| rest.starts_with(':'))
}

/// `who` is the name of the mod, and `reader` reads what it writes. The entity that it has made comes back.
fn apply(
    act: Act,
    who: &str,
    game: &mut dyn AnyGame,
    base: &Base,
    reader: &mut Reader,
    told: &mut Told,
    sent: &mut Vec<Value>,
) -> Result<Option<Entity>> {
    match act {
        Act::Send(command) => sent.push(command),
        Act::Write { path, value } => write_by(game, &path, &value, reader)?,
        Act::Spawn { prefab, name, at } => {
            let world = world(game)?;
            let place = place(world, base, &prefab, &at)?;
            return base.scenes.spawn(world, &prefab, &own_name(who, &name), place).map(Some);
        }
        Act::Remove { entity } => {
            let world = world(game)?;
            let found = world.find(&entity).ok_or_else(|| missing(world, &entity, false))?;
            world.despawn(found);
        }
        Act::Play { sound, at } => {
            let place = match at {
                None => Place::Everywhere,
                Some(at) => {
                    let at: Vec3 = read(&at, base)?;
                    let flat = game.world().is_some_and(is_flat);
                    if flat { Place::Flat(Vec2::new(at.x, at.y)) } else { Place::At(at) }
                }
            };
            told.sounds.push(Sound::new(sound, place));
        }
        // The log is no part of the state.
        Act::Tell(_) => {}
    }
    Ok(None)
}

/// Where a mod wants to make this prefab.
fn place(world: &World, base: &Base, prefab: &str, at: &Value) -> Result<Changes> {
    let at: Vec3 = read(at, base)?;
    let is_flat = base.scenes.is_flat(world.types(), prefab).unwrap_or_else(|| is_flat(world));
    Ok(if is_flat { Vec2::new(at.x, at.y).into() } else { at.into() })
}

/// Take back what a write has done, and say whether it counted among the bodies. The value was there before, so it fits. If
/// it does not, then what was written stays, and whoever counts has to go on with it.
fn undone(act: Act, game: &mut dyn AnyGame, base: &Base, told: &mut Told, site: &Site) -> Result<bool> {
    let touched = Touched::by(&act, game, site);
    let mut reader = Reader::tolerant().give(base.types.clone());
    let mut write = |act: Act, game: &mut dyn AnyGame| apply(act, "", game, base, &mut reader, told, &mut Vec::new());
    write(act.clone(), game)?;
    let is_whole = |game: &mut dyn AnyGame| {
        let mut whole = false;
        in_world(game, site, &mut |world| whole = touched.as_ref().is_some_and(|own| own.is_undone(&act, world)));
        whole
    };
    let mut whole = is_whole(game);
    if let Act::Write { path, value } = &act
        && !whole
        && !value.is_null()
    {
        // A save leaves out what has its default, and a table does not touch what it leaves out.
        write(Act::Write { path: path.clone(), value: Value::Null }, game)?;
        write(act.clone(), game)?;
        whole = is_whole(game);
    }
    match touched {
        Some(touched) if whole => Ok(touched.row.counts),
        _ => Err(Fault::new("a write that was refused could not be undone, so it stands and counts")),
    }
}

fn world(game: &mut dyn AnyGame) -> Result<&mut World> {
    game.world_mut().ok_or_else(|| {
        Fault::new("this game has no world that can be changed").fix("add `fn world_mut` to `impl Game`")
    })
}
/// By what is in it. A world with both kinds counts as one with three directions.
fn is_flat(world: &World) -> bool {
    world.first::<Transform2>().is_some() && world.first::<Transform>().is_none()
}

/// The commands of the player and then those of the mods. `None` if there are none of these.
pub(crate) fn with_sent<G: Game>(
    code: &mut Code,
    commands: &[G::Command],
    base: &Base,
    told: &mut Told,
) -> Option<Vec<G::Command>> {
    let work = code.work.as_mut()?;
    let sent = take(&mut work.sent);
    if sent.is_empty() {
        return None;
    }
    code.sent = true;
    let mut all = commands.to_vec();
    for value in sent {
        match State::<G>::command(value.to_string().as_bytes(), &mut base.reader().finite()) {
            Ok(command) => all.push(command),
            Err(fault) => code.heard.tell(work.tick, "", fault, told),
        }
    }
    Some(all)
}

impl State<dyn AnyGame> {
    pub(crate) fn mods_begin(&mut self, tick: Tick) {
        if let Some(code) = &mut self.mods {
            code.begin(tick, &mut self.game, &self.base, &mut self.told);
        }
    }
    pub(crate) fn mods_end(&mut self, tick: Tick, whole: bool) {
        if let Some(code) = &mut self.mods {
            code.end(tick, whole, &mut self.told);
        }
    }
}

impl<G: ?Sized> State<G> {
    /// What a copy of this state needs. `None` without mods.
    pub(crate) fn mods_memory(&self) -> Option<Memory> {
        self.mods.as_ref().map(|code| code.memory.clone())
    }
    /// The state is now another one, and this has come with it.
    pub(crate) fn mods_go_on(&mut self, memory: Option<Memory>) {
        let live = self.mods.take().and_then(|code| code.live);
        if live.is_some() || memory.is_some() {
            let code = Code { memory: memory.unwrap_or_default(), live, stale: true, ..Code::default() };
            self.mods = Some(Box::new(code));
        }
    }
    /// The same for a recording. No mod runs before its end, also when it knows of none.
    pub(crate) fn mods_play(&mut self, memory: Option<Memory>, until: Tick) {
        self.mods_go_on(memory);
        if let Some(code) = &mut self.mods {
            code.memory.table.get_or_insert_with(|| Arc::new(Table { until: until.0, ..Table::default() }));
        }
    }

    /// Whether code of mods belongs to this session.
    pub(crate) fn mods_live_here(&self) -> bool {
        self.mods.as_ref().is_some_and(|code| code.live.is_some())
    }
    /// Whether it has run, and since then without a break.
    pub(crate) fn mods_run(&self) -> bool {
        self.mods.as_ref().is_some_and(|code| code.since.is_some())
    }

    /// A clock drives the game now, and somebody plays it. In a build for its authors nothing is switched off for its
    /// time, so that a tick can be computed again. In a test only the times count that it gives, see [`lasted`].
    pub(crate) fn mods_watch(&mut self) {
        if let Some((_, live)) =
            self.mods.as_mut().and_then(|code| code.live.as_mut()).filter(|_| !FOR_AUTHORS || cfg!(test))
        {
            live.watch();
        }
    }

    #[cfg(all(test, not(feature = "packaged")))]
    pub(super) fn mods_live(&mut self) -> &mut dyn Live {
        &mut *self.mods.as_mut().unwrap().live.as_mut().unwrap().1
    }
    /// As if the first mod had taken so long in the last tick.
    #[cfg(all(test, not(feature = "packaged"), feature = "p2p"))]
    pub(crate) fn mods_took(&mut self, time: Duration) {
        self.mods_live().took(0, time);
    }

    /// Where the work of the next tick will be.
    pub(crate) fn mods_next(&self) -> Option<Slot> {
        self.mods.as_ref().map(|code| code.slot.clone())
    }
    pub(crate) fn mods_give(&mut self, given: Option<Slot>) {
        if given.is_some() {
            self.mods.get_or_insert_default().given = given;
        }
    }

    /// After each tick. A recording that `runs` will need what was done in it.
    pub(crate) fn mods_note(&mut self, tick: Tick, runs: bool) {
        let Some(code) = &mut self.mods else { return };
        let last = code.last.take();
        if runs {
            code.log.note(tick, last.as_deref(), &code.memory.keeps);
        } else {
            code.log.clear();
        }
    }
    pub(crate) fn mods_log(&mut self) -> Option<&mut Log> {
        self.mods.as_mut().map(|code| &mut code.log)
    }
    /// Add what was done since its start to a recording that ends now.
    pub(crate) fn mods_finish(&self, mut replay: Replay) -> Replay {
        if let Some(code) = &self.mods {
            record::finish(&mut replay, &code.memory, code.log.ticks());
        }
        replay
    }
    /// The start of a recording with what the mods keep.
    pub(crate) fn mods_start(&self, start: Vec<u8>) -> Vec<u8> {
        match &self.mods {
            Some(code) => code.memory.start(start),
            None => start,
        }
    }
    /// The same for a saved game. `None` if they keep nothing.
    pub(crate) fn mods_keeps(&self) -> Option<Value> {
        let keeps = &self.mods.as_ref()?.memory.keeps;
        (!keeps.is_empty()).then(|| record::keeps(keeps))
    }
    /// The bodies that they have in play. `None` without any.
    pub(crate) fn mods_bodies(&self) -> Option<Value> {
        let bodies = &self.mods.as_ref()?.memory.bodies;
        (!bodies.is_empty()).then(|| bodies.to_value())
    }
    pub(crate) fn mods_check_end(&self, until: Tick) -> Result<()> {
        self.mods.as_ref().map_or(Ok(()), |code| code.memory.check_end(until))
    }
    /// See [`Live::seen`].
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn mods_seen(&self) -> Vec<Seen<'_>> {
        self.mods.as_ref().and_then(|code| code.live.as_ref()).map_or_else(Vec::new, |(_, live)| live.seen())
    }
    /// See [`Live::broken`].
    pub(crate) fn mods_broken(&self) -> Option<&BTreeMap<String, Broken>> {
        self.mods.as_ref()?.live.as_ref()?.1.broken()
    }
    /// Whether a command of a mod was in the last tick. Then nobody knows who has asked for something.
    pub(crate) fn mods_sent(&self) -> bool {
        self.mods.as_ref().is_some_and(|code| code.sent)
    }
    /// Whether mods run here, or have run in the recording that is played.
    pub(crate) fn has_mods(&self) -> bool {
        self.mods.is_some()
    }
    pub(crate) fn mods_unanswered(&self) -> u64 {
        self.mods.as_ref().map_or(0, |code| code.unanswered)
    }
}

impl Session<dyn AnyGame> {
    /// Let the code of the mods run that the player has allowed. `again` reads that of a folder anew.
    pub(crate) fn start_code(&mut self, again: bool) {
        let base = self.base().clone();
        let Some(layers) = &base.layers else { return };
        let (runner, faults) = Runner::new(layers, again, &self.state.game, &base);
        faults.iter().for_each(|fault| self.once(&shown(fault.clone())));
        if !runner.names().is_empty() {
            self.run_mods(&runner.names().iter().map(|name| (*name).to_owned()).collect::<Vec<_>>(), Box::new(runner));
        }
    }
    /// Take over code that somebody has built anew, or other rights. What is broken does not take the place of what runs.
    /// The state stays as it is, so a recording goes on.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn reload_code(&mut self) {
        let base = self.base().clone();
        let Some(layers) = &base.layers else { return };
        let (runner, faults) = Runner::new(layers, true, &self.state.game, &base);
        // Whoever has changed the file hears of each mistake, also of one that was there before.
        faults.iter().for_each(|fault| self.fault(&shown(fault.clone())));
        let Some(code) = &mut self.state.mods else { return };
        let Code { live: Some((names, live)), heard, since, .. } = &mut **code else { return };
        // With other rights a question can be answered that was not before.
        *since = None;
        *names = runner.names().into_iter().map(str::to_owned).collect();
        live.reload(runner);
        heard.of.clear();
        let mut told = Told::default();
        heard.wrong(self.tick.0, names, live.wrong(), &mut told);
        told.faults.iter().for_each(|fault| self.fault(fault));
    }
}

impl<G: ?Sized> Session<G> {
    /// Let mods run beside this session from the next tick on. A recording is played after this and not before.
    pub(crate) fn run_mods(&mut self, names: &[String], live: Box<dyn Live>) {
        let names = names.into();
        let code = self.state.mods.get_or_insert_default();
        (code.live, code.stale, code.since) = (Some((names, live)), true, None);
    }
}
