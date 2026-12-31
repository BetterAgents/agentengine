//! The code of mods, run beside a game. Each mod has a sandbox of its own and sees the state as it was before all acts of
//! the tick. What it wants is checked against its rights here, and happens in `code.rs`.
#[cfg(not(feature = "packaged"))]
use super::code::Seen;
use super::code::{Broken, ENTITY, FOR_AUTHORS, Fits, Grown, Keeps, Live, REFUSED, Wrong, lasted};
use super::paid::PART;
use super::reads::{Place, at, gather};
use super::rights::{BODIES, Rights, Site, digest, world_at};
use super::share::{Share, WINDOW};
use super::table::Wish;
use super::{Choice, Layer, Layers};
use crate::any::AnyGame;
use crate::base::Base;
use agentengine_core::{Fault, Result, Tick};
use agentengine_mods::{Act, Module, Running, Sandbox, pack};
use agentengine_reflect::{Map, Value, held_within, serde_json};
use agentengine_world::Entity;
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

/// So many mods with code at most.
pub(super) const MOST: usize = 16;

#[cfg(not(feature = "mods-fast"))]
const SANDBOX: &dyn Sandbox = &agentengine_mods::Wasmi;
#[cfg(feature = "mods-fast")]
const SANDBOX: &dyn Sandbox = &agentengine_mods::Wasmtime;

pub(crate) struct Runner {
    mods: Vec<One>,
    share: Share,
    /// Who has the right to answer which question. The rights are long, and a game asks often.
    answering: BTreeMap<String, Arc<[u8]>>,
    place: Place,
    /// Where the world was when the rights were checked. If there was none, nobody knows yet whether the paths into it are
    /// right.
    checked: Site,
    wrong: Vec<Wrong>,
    /// What they have written into their logs.
    said: Vec<(u8, String)>,
    /// Why the code of a mod does not run, by its name.
    broken: BTreeMap<String, Broken>,
    net: Net,
    /// How many bodies each may still bring into play.
    bodies: Vec<usize>,
    /// Of which one it was told that it takes the most time.
    slow: Option<String>,
}

/// So many entities with something from a mod are looked at in a tick, whether they are still there. More than a mod can
/// add.
const SWEPT: usize = 512;
/// To see how much of it is still there takes longer, so a mod has a quarter of its share for that. One look takes as long
/// as so many parts.
const WEIGHED: usize = 4;
const LOOK: usize = 8;

/// How much of what a mod has made is still there, up to that.
fn still((at_entity, path): &Made, made: usize, world: Option<&[String]>, game: &dyn AnyGame) -> usize {
    let Some(one) = *at_entity else { return held_within(game, path, made) };
    let mut now = 0;
    at(game, world.unwrap_or_default(), &mut |world| {
        // The game can have given it another name.
        let label = world.label(one);
        now = match path.rsplit('/').next().unwrap_or_default() {
            "" => ENTITY.min(made) + held_within(world, &label, made.saturating_sub(ENTITY)),
            component => held_within(world, &format!("{label}/{component}"), made),
        };
    });
    now
}

/// The net below the limits that are counted: no list of prices can be proven to be complete. It is all that depends on
/// the computer, so it only tells, unless somebody plays: see [`Live::watch`]. A recording has what the mods did, also
/// that one has stopped.
#[derive(Default)]
struct Net {
    /// How long the work for each of them took in this tick, and since there was no `excess`.
    took: Vec<[Duration; 2]>,
    /// By how much all of them were above [`Net::MOST`] in each tick.
    excess: Duration,
    is_watched: bool,
}

impl Net {
    const MOST: Duration = Duration::from_millis(12);
    /// More than this in one tick was the computer and not a mod.
    const HICCUP: Duration = Duration::from_millis(100);
    const LONG: Duration = Duration::from_secs(1);

    /// At the end of each tick. The slowest one, if all have taken too much for too long.
    fn turn(&mut self) -> Option<usize> {
        let all: Duration = self.took.iter().map(|[now, _]| *now).sum();
        self.took.iter_mut().for_each(|[now, sum]| *sum += std::mem::take(now).min(Self::HICCUP));
        self.excess = (self.excess + all.min(Self::HICCUP)).saturating_sub(Self::MOST);
        let is_long = self.excess > Self::LONG;
        let most = (0..self.took.len()).max_by_key(|who| self.took[*who][1]).filter(|_| is_long);
        if is_long || self.excess.is_zero() {
            self.excess = Duration::ZERO;
            self.took.fill_with(Default::default);
        }
        most
    }
}

/// What makes one run as it does. As long as it is the same, the mod goes on.
#[derive(PartialEq)]
struct Program {
    rights: Rights,
    every: u32,
    settings: Map<String, Value>,
    wasm: Arc<[u8]>,
}

/// An entity and one of its components, or a path outside of the world. Without either it is the entity itself.
type Made = (Option<Entity>, String);

struct One {
    name: String,
    /// Of the code that lay there. Empty if it could not be read.
    digest: String,
    /// `None` if it cannot run at all.
    program: Option<Program>,
    /// Its code, compiled once. A rewind starts it again and again.
    module: Option<Arc<dyn Module>>,
    /// Because something is wrong with it, and not because it has no code.
    is_broken: bool,
    share: Share,
    /// Its place among those that have a share.
    turn: usize,
    running: Option<Running>,
    /// What it has to see once more, because nothing but its start had place in the last tick.
    pending: Option<Map<String, Value>>,
    /// As a save has it.
    kept: Vec<u8>,
    /// It ran since then.
    ran: bool,
    /// Whether it is asked until the next tick.
    open: bool,
    /// Something went wrong in this tick, so it says nothing more.
    failed: bool,
    /// It was told that there were more questions than it can answer in a tick.
    full: bool,
    /// What it has written while it began.
    begun: String,
    /// The window and the text in it.
    used: (u64, usize),
    /// By how much the state may still grow, see [`Share::store`]. An act can take it below 0.
    store: i64,
    /// What each place has from this mod, and where the search for entities that are gone goes on.
    made: BTreeMap<Made, usize>,
    swept: Option<Made>,
    weighed: Option<Made>,
    /// The window after the last one in which somebody has looked for a name that it could have meant.
    advised: u64,
    /// In this tick it ran or was asked something, and so many of its answers were another value.
    called: bool,
    changed: usize,
}

enum Found {
    /// The mod has none any more.
    Nothing,
    /// The player has not said yes to it. The page with the mods knows that without us.
    Waits(Fault),
    Right(Program),
}

fn program(
    (layer, choice): (&Layer, &Choice),
    allowed: &crate::Mods,
    again: bool,
    game: &dyn AnyGame,
    base: &Base,
    read: &mut String,
) -> Result<Found, Vec<Fault>> {
    let one = |fault: Fault| vec![fault];
    let manifest = &layer.active.manifest;
    let (Some(consent), Some(code)) = (&choice.code, &manifest.code) else { return Ok(Found::Nothing) };
    if !allowed.code {
        return Err(one(Fault::new("this game lets mods run no code").fix("use only the files of the mod")));
    }
    let wasm = layer.wasm(again).map_err(one)?;
    *read = digest(&manifest.name, code, &wasm);
    if let Err(fault) = layer.check(consent, read) {
        return Ok(Found::Waits(fault));
    }
    let rights = Rights::new(code, allowed, game, base)?;
    let settings = manifest.settings_for(choice).map_err(one)?;
    Ok(Found::Right(Program { rights, every: code.every, settings, wasm }))
}

impl Runner {
    fn answering(&mut self, name: &str) -> Arc<[u8]> {
        if let Some(who) = self.answering.get(name) {
            return who.clone();
        }
        let who = (0..).zip(&self.mods).filter(|(_, one)| one.may_answer(name)).map(|(who, _)| who).collect::<Arc<_>>();
        self.answering.insert(name.to_owned(), who.clone());
        who
    }

    /// The mods of a set whose code may run, and what is wrong with the others. `again` reads the code of a folder anew.
    /// Nothing of a mod runs before [`restore`](Live::restore).
    pub fn new(layers: &Layers, again: bool, game: &dyn AnyGame, base: &Base) -> (Self, Vec<Fault>) {
        let (mut mods, mut faults, mut broken) = (Vec::new(), Vec::new(), BTreeMap::new());
        for (layer, choice) in layers.with_code() {
            let name = &layer.active.manifest.name;
            let mut tell = |fault: Fault| {
                let file = if fault.file.is_empty() { format!("mods/{name}/mod.toml") } else { fault.file };
                faults.push(Fault {
                    cause: format!("the code of `{name}` does not run: {}", fault.cause),
                    file,
                    ..fault
                });
            };
            let mut digest = String::new();
            let found = if mods.len() == MOST {
                Err(vec![Fault::new(format!("a game runs the code of {MOST} mods")).fix("switch another one off")])
            } else {
                program((layer, choice), &layers.permissions, again, game, base, &mut digest)
            };
            let (program, is_broken) = match found {
                Ok(Found::Nothing) => (None, false),
                Ok(Found::Right(program)) => (Some(program), false),
                Ok(Found::Waits(fault)) => {
                    tell(fault);
                    (None, true)
                }
                Err(faults) => {
                    let why = faults.first().map_or_else(String::new, ToString::to_string);
                    broken.insert(name.clone(), Broken { why, digest: digest.clone() });
                    faults.into_iter().for_each(tell);
                    (None, true)
                }
            };
            if mods.len() == MOST {
                continue;
            }
            mods.push(One { digest, ..One::new(name, program, is_broken) });
        }
        // By the set alone, so that no mod can tell what the others do.
        let on = mods.iter().filter(|one| one.program.is_some()).count();
        let share = Share::of(on);
        mods.iter_mut().for_each(|one| one.share = share);
        for (turn, one) in mods.iter_mut().filter(|one| one.program.is_some()).enumerate() {
            one.turn = turn;
        }
        // To look at large meshes for the first time takes long, and nobody waits for it here.
        if let Some(world) = game.world().filter(|_| on > 0 && layers.permissions.bodies > 0) {
            _ = super::cells::Ground::of(world, base);
        }
        let net = Net { took: vec![Default::default(); mods.len()], ..Net::default() };
        (
            Self {
                mods,
                share,
                answering: BTreeMap::new(),
                place: Place::default(),
                checked: world_at(game),
                wrong: Vec::new(),
                said: Vec::new(),
                broken,
                net,
                bodies: Vec::new(),
                slow: None,
            },
            faults,
        )
    }

    pub fn names(&self) -> Vec<&str> {
        self.mods.iter().map(|one| one.name.as_str()).collect()
    }

    /// Check the rights again when the world is there for the first time, or in another place. Without a world they stay.
    fn check_again(&mut self, game: &dyn AnyGame, base: &Base) {
        self.place.follow(game);
        let site = self.place.site();
        if *site == Site::Nowhere || *site == self.checked {
            return;
        }
        self.checked = site.clone();
        self.answering.clear();
        let Some(layers) = &base.layers else { return };
        for (who, one) in (0..).zip(&mut self.mods) {
            let mut all = layers.with_code().map(|(layer, _)| &layer.active.manifest);
            let code = all.find(|manifest| manifest.name == one.name).and_then(|manifest| manifest.code.as_ref());
            let (Some(program), Some(code)) = (&mut one.program, code) else { continue };
            match Rights::new(code, &layers.permissions, game, base) {
                Ok(rights) => program.rights = rights,
                Err(faults) => {
                    (one.program, one.running, one.is_broken) = (None, None, true);
                    let tell = |fault: Fault| one.wrong(who, fault.at(format!("mods/{}/mod.toml", one.name), 0));
                    self.wrong.extend(faults.into_iter().map(tell));
                }
            }
        }
    }
}

impl Live for Runner {
    fn tick(&mut self, tick: Tick, game: &dyn AnyGame, base: &Base) -> Vec<(u8, Act)> {
        self.check_again(game, base);
        let mut acts = Vec::new();
        for (who, one) in (0..).zip(&mut self.mods) {
            let began = Instant::now();
            (one.called, one.changed) = (false, 0);
            one.sweep(self.place.keys(), game);
            one.store = (one.store + one.share.filled).min(one.share.store);
            let bodies = self.bodies.get(usize::from(who)).copied().unwrap_or(0);
            let wanted = one.tick(tick, &self.place, game, bodies).unwrap_or_else(|fault| {
                self.wrong.push(one.wrong(who, fault));
                Vec::new()
            });
            let (mut refused, mut left) = (0, one.share.acts);
            for act in wanted {
                let Some(program) = &one.program else { break };
                let Some(rest) = left.checked_sub(program.rights.weight(&act)) else {
                    self.wrong.push(one.wrong(who, many_acts(one.share.acts)));
                    break;
                };
                left = rest;
                let advise = FOR_AUTHORS && one.advised != tick.0 / WINDOW + 1;
                match program.rights.allow(&act, self.place.keys()) {
                    Ok(()) if one.spend(tick, text(&(&one.name, act.clone().into_value()))) => acts.push((who, act)),
                    Ok(()) => {
                        self.wrong.push(one.wrong(who, too_much()));
                        break;
                    }
                    Err(mut fault) => {
                        if let Some(program) = one.program.as_ref().filter(|_| advise) {
                            fault = program.rights.advise(&act, fault, game, base);
                        }
                        one.advised = tick.0 / WINDOW + 1;
                        refused += 1;
                        self.wrong.push(one.wrong(who, fault));
                        if refused == REFUSED {
                            self.wrong.extend(one.fail(who, refused_much()));
                            break;
                        }
                    }
                }
            }
            self.net.took[usize::from(who)][0] += lasted(began);
        }
        acts
    }

    fn fail(&mut self, who: u8, fault: Fault) {
        if let Some(one) = self.mods.get_mut(usize::from(who)) {
            self.wrong.extend(one.fail(who, fault));
        }
    }

    fn leaves(&mut self, bodies: Vec<usize>) {
        self.bodies = bodies;
    }

    fn share(&self) -> Share {
        self.share
    }

    fn took(&mut self, who: u8, time: Duration) {
        self.net.took[usize::from(who)][0] += time;
    }

    fn watch(&mut self) {
        self.net.is_watched = true;
    }

    fn slow(&mut self) -> Option<(Fault, bool)> {
        let one = &mut self.mods[self.net.turn()?];
        let is_off = self.net.is_watched;
        if !is_off && self.slow.is_some() {
            return None;
        }
        let cause =
            format!("`{}` took the game more than {} ms in a tick for too long", one.name, Net::MOST.as_millis());
        let fault = if is_off {
            one.running.iter_mut().for_each(Running::stop);
            Fault::new(cause + ", so its code is off until you load or start again")
        } else {
            self.slow = Some(one.name.clone());
            Fault::new(cause).fix("switch it off if the game does not run well")
        };
        let why = Broken { why: agentengine_assets::shown(&fault.to_string()), digest: one.digest.clone() };
        self.broken.insert(one.name.clone(), why);
        Some((fault, is_off))
    }

    fn store(&self, who: u8) -> i64 {
        self.mods.get(usize::from(who)).map_or(0, |one| one.store)
    }

    fn grants(&self, who: u8, wish: &Wish<'_>) -> bool {
        let program = self.mods.get(usize::from(who)).and_then(|one| one.program.as_ref());
        program.is_some_and(|program| program.rights.grants(wish, self.place.keys()))
    }

    fn grew(&mut self, who: u8, what: Grown) {
        if let Some(one) = self.mods.get_mut(usize::from(who)) {
            one.grew(what);
        }
    }

    #[cfg(not(feature = "packaged"))]
    fn seen(&self) -> Vec<Seen<'_>> {
        fn seen(one: &One) -> Seen<'_> {
            let running = one.running.as_ref();
            Seen {
                name: &one.name,
                called: one.called,
                spent: running.filter(|_| one.called).map(Running::spent).unwrap_or_default(),
                reads: running.map(Running::reads),
                changed: one.changed,
            }
        }
        self.mods.iter().map(seen).collect()
    }

    fn answers(&mut self, name: &str) -> bool {
        self.answering(name).iter().any(|who| self.mods[usize::from(*who)].open)
    }

    fn answer(&mut self, tick: Tick, name: &str, asked: &Value, fits: Fits<'_>) -> Value {
        let mut value = asked.clone();
        for &who in &*self.answering(name) {
            let one = &mut self.mods[usize::from(who)];
            if !one.open || one.failed {
                continue;
            }
            let Some(running) = &mut one.running else { continue };
            one.ran = true;
            let began = Instant::now();
            let answer = running.answer(name, value.clone());
            // The mod is not to blame, and the value of before stands. The second is told once.
            let mut skipped = running.recovery_only();
            if running.no_more_answers() {
                skipped = std::mem::replace(&mut one.full, true);
            }
            match answer {
                // Each answer is written down, also one that changes nothing.
                Ok(answer) if !one.spend(tick, HASH + text(&answer)) => self.wrong.push(one.wrong(who, too_much())),
                Ok(answer) if pack::same(&answer, &value) => {}
                Ok(answer) => {
                    // What a short text stands for counts as if it were written out, also if it does not fit.
                    let had = one.share.text.saturating_sub(one.used.1) / PART;
                    let mut left = had;
                    let done = fits(&answer, &mut left);
                    let made = (had - left) * PART;
                    match done {
                        _ if made > 0 && !one.spend(tick, made) => self.wrong.push(one.wrong(who, too_much())),
                        Ok(()) => {
                            one.changed += 1;
                            value = answer;
                        }
                        Err(fault) => {
                            let cause = format!("its answer to `{name}`: {}", fault.cause);
                            self.wrong.push(one.wrong(who, Fault { cause, ..fault }));
                        }
                    }
                }
                Err(fault) => {
                    one.failed = true;
                    if !skipped {
                        self.wrong.push(one.wrong(who, fault));
                    }
                }
            }
            self.net.took[usize::from(who)][0] += lasted(began);
        }
        value
    }

    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        let mut all = Vec::new();
        for (who, one) in (0..).zip(&mut self.mods) {
            let ran = std::mem::take(&mut one.ran);
            one.called = ran;
            let began = Instant::now();
            if let Some(running) = one.running.as_mut().filter(|_| ran)
                && let Err(fault) = running.settle()
            {
                self.wrong.push(one.wrong(who, fault));
            }
            if FOR_AUTHORS {
                self.said.extend(one.notes(ran).into_iter().map(|line| (who, line)));
                self.wrong.extend(one.unseen().into_iter().map(|fault| one.wrong(who, fault)));
            }
            if ran && one.keep() {
                all.push((who, one.kept.clone()));
            }
            self.net.took[usize::from(who)][0] += lasted(began);
        }
        all
    }

    fn restore(&mut self, keeps: &Keeps) {
        for (who, one) in (0..).zip(&mut self.mods) {
            if one.program.is_some() {
                self.broken.remove(&one.name);
            }
            one.kept = keeps.get(&one.name).map_or_else(Vec::new, |bytes| bytes.to_vec());
            if let Err(fault) = one.start() {
                self.wrong.push(one.wrong(who, fault));
            }
        }
    }

    fn reload(&mut self, mut next: Self) {
        for (who, one) in (0..).zip(&mut next.mods) {
            let Some(at) = self.mods.iter().position(|old| old.name == one.name) else { continue };
            let mut old = self.mods.swap_remove(at);
            let goes_on = one.is_broken || (one.program == old.program && one.share == old.share);
            if goes_on && old.running.is_some() {
                // What was wrong with a file is repaired if it says again what runs.
                if let Some(text) = self.broken.remove(&old.name).filter(|_| old.is_off()) {
                    next.broken.entry(old.name.clone()).or_insert(text);
                }
                old.turn = one.turn;
                *one = old;
                continue;
            }
            old.keep();
            if let (Some(new), Some(before)) = (&one.program, &old.program)
                && new.wasm == before.wasm
            {
                one.module.clone_from(&old.module);
            }
            one.kept.clone_from(&old.kept);
            one.ran = true;
            if one.program.is_none() {
                continue;
            }
            if let Err(fault) = one.open() {
                // What ran before goes on until somebody has repaired it.
                let why = agentengine_assets::shown(&fault.to_string());
                next.broken.insert(one.name.clone(), Broken { why, digest: one.digest.clone() });
                next.wrong.push(one.wrong(who, fault));
                *one = old;
            }
        }
        next.net.is_watched = self.net.is_watched;
        next.wrong.splice(0..0, self.wrong.drain(..));
        next.said.splice(0..0, self.said.drain(..));
        *self = next;
    }

    fn wrong(&mut self) -> Vec<Wrong> {
        for Wrong { who, fault, .. } in self.wrong.iter().filter(|wrong| wrong.last) {
            let one = &self.mods[usize::from(*who)];
            if self.slow.take_if(|name| *name == one.name).is_some() {
                self.broken.remove(&one.name);
            }
            self.broken.entry(one.name.clone()).or_insert_with(|| Broken {
                why: agentengine_assets::shown(&fault.to_string()),
                digest: one.digest.clone(),
            });
        }
        std::mem::take(&mut self.wrong)
    }

    fn said(&mut self) -> Vec<(u8, String)> {
        std::mem::take(&mut self.said)
    }

    fn broken(&self) -> Option<&BTreeMap<String, Broken>> {
        Some(&self.broken)
    }
}

fn too_much() -> Fault {
    Fault::new("it did more than a recording can hold, so it rests for a second")
        .fix("write only what has changed, or every few ticks")
}

/// For a mod whose requests cannot be done: the time that they take is not its own.
pub(super) fn refused_much() -> Fault {
    Fault::new(format!("{REFUSED} of its requests in this tick could not be done, so the others are left out"))
        .fix("ask only for what is there and what it may do")
}

fn many_acts(most: usize) -> Fault {
    Fault::new(format!("it asks for more than {most} things in this tick, so the others are left out"))
        .fix("spread them over more ticks, or give it fewer and shorter rights")
}

/// The hash of a question at most, with what stands around an answer.
const HASH: usize = 24;

/// How many bytes this has in a recording.
fn text(value: &impl serde::Serialize) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(1);
    // Neither a value nor the counter can fail.
    _ = serde_json::to_writer(&mut count, value);
    count.0
}

impl One {
    fn new(name: &str, program: Option<Program>, is_broken: bool) -> Self {
        Self {
            name: name.to_owned(),
            digest: String::new(),
            program,
            module: None,
            is_broken,
            share: Share::of(1),
            turn: 0,
            running: None,
            pending: None,
            kept: Vec::new(),
            ran: false,
            open: false,
            failed: false,
            full: false,
            begun: String::new(),
            used: (0, 0),
            store: 0,
            made: BTreeMap::new(),
            swept: None,
            weighed: None,
            advised: 0,
            called: false,
            changed: 0,
        }
    }

    fn may_answer(&self, name: &str) -> bool {
        self.program.as_ref().is_some_and(|program| program.rights.may_answer(name))
    }

    fn is_off(&self) -> bool {
        self.running.as_ref().is_none_or(Running::disabled)
    }

    /// Whoever tells it names the mod.
    fn wrong(&self, who: u8, mut fault: Fault) -> Wrong {
        if let Some(cause) = fault.cause.strip_prefix(&format!("mod `{}`: ", self.name)) {
            fault.cause = cause.to_owned();
        }
        Wrong { who, fault, last: self.is_off() }
    }

    /// This tick counts as a failed one.
    fn fail(&mut self, who: u8, fault: Fault) -> Option<Wrong> {
        let running = self.running.as_mut()?;
        let fault = running.fail(fault);
        self.open &= !running.disabled();
        Some(self.wrong(who, fault))
    }

    fn tick(&mut self, tick: Tick, place: &Place, game: &dyn AnyGame, bodies: usize) -> Result<Vec<Act>> {
        let mut rests = self.used.0 == tick.0 / WINDOW && self.used.1 > self.share.text;
        let is_new = self.running.as_ref().is_some_and(Running::starts_anew);
        rests |= is_new && !self.share.may_start(self.turn, tick.0);
        self.open = !self.is_off() && !rests;
        self.failed = false;
        let (Some(program), Some(running), true) = (&self.program, &mut self.running, self.open) else {
            return Ok(Vec::new());
        };
        let reads = match self.pending.take() {
            Some(pending) => Ok(Some(pending)),
            None if tick.0.is_multiple_of(program.every.into()) => {
                gather(&program.rights.reads, place, game, &self.share).map(|mut reads| {
                    if program.rights.reads.iter().any(|path| path == BODIES) {
                        reads.insert(BODIES.to_owned(), bodies.into());
                    }
                    Some(reads)
                })
            }
            None => Ok(None),
        };
        let reads = match reads {
            Ok(Some(reads)) => reads,
            Ok(None) => {
                // It may be asked, and that has a budget for each tick.
                let ready = if is_new || program.rights.answers_any() { running.skip_tick() } else { Ok(()) };
                self.failed = ready.is_err();
                self.open = !running.disabled();
                return ready.map(|()| Vec::new());
            }
            Err(fault) => {
                // It has cost the time all the same.
                let fault = running.skip_tick().map_or_else(|other| other, |()| running.fail(fault));
                self.failed = true;
                self.open = !running.disabled();
                return Err(fault);
            }
        };
        self.ran = true;
        let acts = running.tick(&reads);
        self.open = !running.disabled();
        self.failed = acts.is_err();
        if running.recovery_only() {
            self.pending = Some(reads);
            return Ok(Vec::new());
        }
        acts
    }

    /// Whether a recording can still hold this. After the first thing that it cannot, the mod does nothing more in the
    /// window.
    fn spend(&mut self, tick: Tick, size: usize) -> bool {
        let window = tick.0 / WINDOW;
        if self.used.0 != window {
            self.used = (window, 0);
        }
        self.used.1 = self.used.1.saturating_add(size);
        let fits = self.used.1 <= self.share.text;
        if !fits {
            (self.used.1, self.failed) = (self.share.text + 1, true);
        }
        fits
    }

    /// Whoever writes a text shorter gets back what it took before, but nothing for what the game has made. It owes no more
    /// than is there: somebody else can have made it shorter in between.
    fn grew(&mut self, Grown { at, path, before, now }: Grown) {
        let key = (at, path);
        let made = self.made.get(&key).copied().unwrap_or(0);
        self.owes(key, made, (made + now).saturating_sub(before).min(now));
    }
    fn owes(&mut self, key: Made, before: usize, now: usize) {
        self.store += before as i64 - now as i64;
        if now > 0 {
            self.made.insert(key, now);
        } else {
            self.made.remove(&key);
        }
    }

    /// Give back what is gone, whoever has removed it or made it shorter.
    fn sweep(&mut self, world: Option<&[String]>, game: &dyn AnyGame) {
        // To see whether an entity is there takes nearly nothing.
        for key in self.next(&self.swept, SWEPT) {
            let mut is_there = key.0.is_none();
            if let (Some(one), Some(world)) = (key.0, world) {
                at(game, world, &mut |world| is_there = world.contains(one));
            }
            if !is_there {
                let made = self.made[&key];
                self.owes(key.clone(), made, 0);
            }
            self.swept = Some(key);
        }
        let mut left = self.share.changed / WEIGHED;
        for key in self.next(&self.weighed, left / LOOK + 1) {
            let made = self.made[&key];
            let now = still(&key, made, world, game);
            if now < made {
                self.owes(key.clone(), made, now);
            }
            self.weighed = Some(key);
            left = left.saturating_sub(LOOK + now);
            if left == 0 {
                break;
            }
        }
    }
    /// Those after this one, and from the first again after the last.
    fn next(&self, last: &Option<Made>, count: usize) -> Vec<Made> {
        let from = last.clone().map_or(Bound::Unbounded, Bound::Excluded);
        let next: Vec<_> = self.made.range((from, Bound::Unbounded)).take(count).map(|(key, _)| key.clone()).collect();
        if !next.is_empty() {
            return next;
        }
        self.made.keys().take(count).cloned().collect()
    }

    /// What it has written into its log in this tick, and while it began.
    fn notes(&mut self, ran: bool) -> Vec<String> {
        let mut all = std::mem::take(&mut self.begun);
        if let Some(running) = self.running.as_ref().filter(|_| ran) {
            all.push_str(running.log());
        }
        all.lines().filter(|line| !line.is_empty()).map(str::to_owned).collect()
    }

    /// The paths that it has looked for, and that it could never see.
    fn unseen(&mut self) -> Vec<Fault> {
        let (Some(program), Some(running)) = (&self.program, &mut self.running) else { return Vec::new() };
        let mut missed = running.take_missed();
        missed.retain(|path| !program.rights.sees(path));
        let fault = |path: String| {
            Fault::new(format!("it looks for `{path}`, and nothing in `reads` of its mod.toml stands for that"))
                .fix("write it there, or look for a path that is there")
        };
        missed.into_iter().map(fault).collect()
    }

    /// Bring what a save has up to date. `false` if it was.
    fn keep(&mut self) -> bool {
        let (Some(program), Some(running)) = (&self.program, &self.running) else { return false };
        // Only a question between two calls can see what was read before.
        let reads = (program.every > 1 && program.rights.answers_any()).then(|| running.reads());
        let kept = write_kept(running.kept(), reads, self.pending.as_ref());
        let changed = kept != self.kept;
        self.kept = kept;
        changed
    }

    /// Go on from what it has kept, or else from nothing.
    fn start(&mut self) -> Result<()> {
        (self.used, self.failed, self.open, self.full) = ((0, 0), false, false, false);
        (self.running, self.pending) = (None, None);
        if self.program.is_none() {
            return Ok(());
        }
        let Err(fault) = self.open() else { return Ok(()) };
        if self.kept.is_empty() {
            return Err(fault);
        }
        let kept = std::mem::take(&mut self.kept);
        if let Err(fault) = self.open() {
            self.kept = kept;
            return Err(fault);
        }
        self.ran = true;
        Err(Fault {
            cause: format!("it begins with nothing, because what it has kept does not fit: {}", fault.cause),
            ..fault
        })
    }

    fn open(&mut self) -> Result<()> {
        let Some(program) = &self.program else { return Err(Fault::new("it has no code that can run")) };
        let Kept { own, mut reads, mut pending } = read_kept(&self.kept)?;
        for all in [Some(&mut reads), pending.as_mut()].into_iter().flatten() {
            all.retain(|path, _| program.rights.may_read(path));
        }
        let limits = self.share.limits;
        let settings = Value::Object(program.settings.clone());
        let module = match &self.module {
            Some(module) => module.clone(),
            None => self.module.insert(SANDBOX.compile(&program.wasm, limits)?).clone(),
        };
        let running = Running::start(&*module, &self.name, limits, own, settings, &reads)?;
        self.begun = running.log().to_owned();
        (self.store, self.made) = (self.share.store, BTreeMap::new());
        (self.swept, self.weighed) = (None, None);
        self.running = Some(running);
        self.pending = pending;
        Ok(())
    }
}

/// What a mod has kept. After a zero only that. After a one its length comes first, and then what it has read and what
/// it has to read once more, or null.
struct Kept<'a> {
    own: &'a [u8],
    reads: Map<String, Value>,
    pending: Option<Map<String, Value>>,
}

fn write_kept(own: &[u8], reads: Option<&Map<String, Value>>, pending: Option<&Map<String, Value>>) -> Vec<u8> {
    if reads.is_none_or(Map::is_empty) && pending.is_none() {
        return if own.is_empty() { Vec::new() } else { [&[0], own].concat() };
    }
    let value = |map: Option<&Map<String, Value>>| map.map_or(Value::Null, |map| Value::Object(map.clone()));
    let mut more = pack::encode(&Value::Array(vec![value(reads), value(pending)]));
    if more.is_err() {
        // Two snapshots can be too much. Then what it has to read once more is left out, and it reads that anew.
        more = pack::encode(&Value::Array(vec![value(reads), Value::Null]));
    }
    [&[1], &(own.len() as u32).to_le_bytes()[..], own, &more.unwrap_or_default()].concat()
}

fn read_kept(bytes: &[u8]) -> Result<Kept<'_>> {
    let broken = || Fault::new("what it has kept is damaged").fix("load another save");
    match bytes.split_first() {
        None => Ok(Kept { own: &[], reads: Map::new(), pending: None }),
        Some((0, own)) => Ok(Kept { own, reads: Map::new(), pending: None }),
        Some((1, rest)) => {
            let (length, rest) = rest.split_first_chunk::<4>().ok_or_else(broken)?;
            let (own, more) = rest.split_at_checked(u32::from_le_bytes(*length) as usize).ok_or_else(broken)?;
            let mut maps = match pack::decode(more) {
                Ok(Value::Array(two)) if two.len() == 2 => two.into_iter(),
                _ if more.is_empty() => return Ok(Kept { own, reads: Map::new(), pending: None }),
                _ => return Err(broken()),
            };
            let mut next = || match maps.next() {
                Some(Value::Object(map)) => Ok(Some(map)),
                Some(Value::Null) => Ok(None),
                _ => Err(broken()),
            };
            Ok(Kept { own, reads: next()?.unwrap_or_default(), pending: next()? })
        }
        _ => Err(broken()),
    }
}
