//! When the same commands do not give the same state twice: the first tick, the system and the values that differ.
//!
//! Two runs go through the same ticks. Once they have parted, two copies from shortly before go there again, and every
//! [`Step::system`](crate::Step::system) keeps the world that it finds. What lies outside of the world, such as a field
//! of the game or the physics, can only be compared after the step.
use crate::any::AnyGame;
use crate::crash::guard;
use crate::game::Game;
use crate::order::called;
use crate::session::{EVERY, State};
use agentengine_core::{Result, Tick};
use agentengine_reflect::{Reflect, Value, brief, diff, state_hash};
use agentengine_sim::{Replay, Simulation};
use agentengine_world::World;
use std::fmt;
use std::panic::Location;

/// What to look for when two runs of the same commands part.
pub(crate) const HIDDEN: &str = "what is not part of the state: a static, a clock, a HashMap, a skipped field";
/// The same for a state that was saved and loaded.
pub(crate) const UNSAVED: &str = "a field with `#[reflect(skip)]` or `#[reflect(transient)]` that a step reads";

const THERE: &str = "look there";
const STEP: &str = "look in the step";

/// Where two runs have parted. As text it goes on after "they part": `at tick 7, after .. began and before ..`.
pub(crate) struct Blame {
    text: String,
    look: &'static str,
    /// The step calls no system by its name.
    nameless: bool,
}

impl fmt::Display for Blame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl Blame {
    fn new(place: impl fmt::Display, look: &'static str, values: &str) -> Self {
        Self { text: format!("{place}: {values}"), look, nameless: false }
    }
    /// `what` is [`HIDDEN`] or [`UNSAVED`].
    pub fn fix(&self, what: &str) -> String {
        let names = "; `step.system(world, \"name\")` in the first line of each system lets this say which one it is";
        format!("{} for {what}{}", self.look, if self.nameless { names } else { "" })
    }
}

/// A system that has begun, and the world that it has found.
struct Found {
    name: &'static str,
    at: &'static Location<'static>,
    world: World,
}

impl fmt::Display for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&called(self.name, self.at))
    }
}

/// What one tick has come across, while somebody looks.
#[derive(Default)]
pub(crate) struct Sight {
    tick: Tick,
    commands: Vec<Value>,
    found: Vec<Found>,
    /// The hashes of the state and of its world after the step of the game, before the engine does the rest.
    end: Option<(u64, Option<u64>)>,
}

impl Sight {
    pub fn begin(&mut self, tick: Tick, commands: Vec<Value>) {
        (self.tick, self.commands) = (tick, commands);
    }
    pub fn system(&mut self, name: &'static str, at: &'static Location<'static>, world: &World) {
        self.found.push(Found { name, at, world: world.clone() });
    }
    pub fn end(&mut self, game: &dyn AnyGame) {
        self.end = Some((state_hash(game), game.world().map(|world| state_hash(world))));
    }
}

/// The first three values that differ, such as `` `score` is 1 and 2 ``.
pub(crate) fn told(one: &dyn Reflect, other: &dyn Reflect) -> String {
    values(one, other, "", |_| true)
}

fn values(one: &dyn Reflect, other: &dyn Reflect, folder: &str, counts: impl Fn(&str) -> bool) -> String {
    let mut changes = diff(&one.to_value(), &other.to_value());
    if changes.is_empty() {
        // Such as the numbers that the next entities get.
        changes = diff(&one.to_save(), &other.to_save());
    }
    let brief = |value: &Value| if value.is_null() { "nothing".into() } else { brief(value) };
    let first = changes.iter().filter(|change| counts(&change.path)).take(3);
    let first: Vec<String> = first
        .map(|change| format!("`{folder}{}` is {} and {}", change.path, brief(&change.before), brief(&change.after)))
        .collect();
    if first.is_empty() { "no value that can be shown".into() } else { first.join("; ") }
}

/// What stands before the paths of the world in those of the game: `world/`.
fn folder(game: &dyn Reflect) -> String {
    let mut folder = String::new();
    game.each_part(&mut |part| {
        if folder.is_empty() && part.item.as_any().is_some_and(|any| any.is::<World>()) {
            folder = format!("{}/", part.key);
        }
    });
    folder
}

/// Two states that already differ before anybody has made a step.
pub(crate) fn begun(one: &dyn AnyGame, other: &dyn AnyGame) -> Option<Blame> {
    (state_hash(one) != state_hash(other)).then(|| Blame::new("before the next tick", STEP, &told(one, other)))
}

/// Let `step` take both one tick further. If they are different after it, tell since when.
pub(crate) fn apart<G: Game, T>(
    pair: &mut [T; 2],
    state: fn(&mut T) -> &mut State<G>,
    mut step: impl FnMut(&mut T),
) -> Option<Blame> {
    let sights = pair.each_mut().map(|one| {
        state(one).order.sight = Some(Sight::default());
        step(one);
        state(one).order.sight.take().unwrap_or_default()
    });
    let [one, other] = pair.each_mut().map(|one| &state(one).game);
    (state_hash(one) != state_hash(other)).then(|| find(&sights, one, other))
}

fn find([a, b]: &[Sight; 2], one: &dyn AnyGame, other: &dyn AnyGame) -> Blame {
    let at = format!("at tick {}", a.tick.0);
    if a.commands != b.commands {
        let [first, second] = [a, b].map(|sight| brief(&Value::Array(sight.commands.clone())));
        let look = "look in `Game::controls` and `Game::ui`";
        return Blame::new(format!("{at}, with other commands"), look, &format!("{first} and {second}"));
    }
    let folder = folder(one);
    let mut last: Option<&Found> = None;
    for i in 0..a.found.len().max(b.found.len()) {
        let next = [a, b].map(|sight| sight.found.get(i));
        let after = last.map(|last| format!("after {last} began"));
        let same = matches!(next, [Some(x), Some(y)] if (x.name, x.at) == (y.name, y.at));
        if let [Some(x), Some(y)] = next
            && state_hash(&x.world) != state_hash(&y.world)
        {
            let place = match after {
                Some(after) if same => format!("{after} and before {x}"),
                Some(after) => after,
                None if same => format!("before the first system, {x}"),
                None => "before the first system".into(),
            };
            return Blame::new(format!("{at}, {place}"), THERE, &values(&x.world, &y.world, &folder, |_| true));
        }
        if !same {
            let [x, y] = next.map(|next| next.map_or_else(|| "none".into(), Found::to_string));
            let after = after.unwrap_or_else(|| "at the first system".into());
            let place = format!("{at}, {after}, where one calls {x} next and the other {y}");
            return Blame::new(place, THERE, &told(one, other));
        }
        last = next[0];
    }
    let place = match (a.end, b.end, last) {
        (Some((x, _)), Some((y, _)), _) if x == y => {
            let place = format!("{at}, after the step of the game, in what the engine does then (figures, cameras)");
            return Blame::new(
                place,
                "look in what the step asks the engine for, such as `step.cut`,",
                &told(one, other),
            );
        }
        (Some((_, Some(x))), Some((_, Some(y))), _) if x == y => {
            let outside = |path: &str| folder.is_empty() || !path.starts_with(&folder);
            return Blame {
                nameless: last.is_none(),
                ..Blame::new(format!("{at}, outside of the world"), STEP, &values(one, other, "", outside))
            };
        }
        (.., Some(last)) => format!("{at}, after the last system, {last}, began"),
        _ => return Blame { nameless: true, ..Blame::new(at, STEP, &told(one, other)) },
    };
    Blame::new(place, THERE, &told(one, other))
}

/// Play a recording twice, up to `until` at most. `None` if both runs are the same, and a fault if one of them fails.
pub(crate) fn twice<G: Game>(replay: &Replay, until: Tick) -> Result<Option<Blame>> {
    guard(|| search::<G>(replay, until.min(replay.until)))?
}

fn search<G: Game>(replay: &Replay, until: Tick) -> Result<Option<Blame>> {
    // Each begins by itself, so that both have their own of what is hidden.
    let begin = || State::<G>::restore_replay(replay.seed, &replay.start);
    let commands = |tick: Tick| -> Result<Vec<G::Command>> {
        let first = replay.commands.partition_point(|(at, _)| *at < tick);
        let due = replay.commands[first..].iter().take_while(|(at, _)| *at == tick);
        due.map(|(_, bytes)| State::<G>::read_command(bytes)).collect()
    };
    let mut pair = [begin()?, begin()?];
    let mut from = replay.from;
    while from < until {
        let end = Tick(from.0.saturating_add(u64::from(EVERY)).min(until.0));
        let mut slow = pair.each_ref().map(State::beside);
        for tick in (from.0 + 1..=end.0).map(Tick) {
            let due = commands(tick)?;
            for state in &mut pair {
                state.step(tick, &due);
                if let Some(fault) = state.map_fault() {
                    return Err(fault.clone());
                }
            }
        }
        if pair[0].state_hash() != pair[1].state_hash() {
            for tick in (from.0 + 1..=end.0).map(Tick) {
                let due = commands(tick)?;
                let blame = apart(&mut slow, |state| state, |state| state.step(tick, &due));
                if let Some(fault) = slow.iter().find_map(State::map_fault) {
                    return Err(fault.clone());
                }
                if blame.is_some() {
                    return Ok(blame);
                }
            }
            // This time they were the same.
            let place = format!("between tick {} and {}", from.0, end.0);
            return Ok(Some(Blame::new(place, STEP, &told(&pair[0].game, &pair[1].game))));
        }
        from = end;
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
