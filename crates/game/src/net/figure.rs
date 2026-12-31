//! The figures of replicated roots move on a guest. No game registers it. What the place of a root shows, such as how
//! fast it walks, each guest works out for itself. The host sends the rest beside the fields, and only when it changes:
//! whether the figure is on the ground or crouched, its state, and what its layers do.
use super::plan::NetId;
use crate::figures::TOLD;
use crate::library::Library;
use crate::speak;
use agentengine_animation::{Animator, Beginning, FADE, Led, Parameter, Playing, Wish, animate_led};
use agentengine_core::math::real;
use agentengine_core::{Fault, Quat, Result, Tick, Vec3};
use agentengine_net::Wire;
use agentengine_net::stream::{get, malformed, put};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// So many ticks a figure has to be off the ground before its guests hear of it. After a bump it is back before that,
/// and so is a graph that jumps for a tenth of a second at least. Guests see it some ticks later anyway.
const HOLD: u64 = 8;
/// So long, in ticks, a guest remembers which states the figure of its own player has reached without the host.
const OWN: u64 = 60;
/// So many layers of a figure its guests get. The time that a figure takes grows with their square.
const LAYERS: usize = 32;
/// So many bytes the name of a state or a layer has at most. Anybody can write a longer one, and it would not fit.
const NAME: usize = 256;
// The body and all layers, each with two names, always fit into one message.
const _: () = assert!(3 + (1 + LAYERS) * (2 * (2 + NAME) + 5) <= agentengine_net::stream::FRAME / 2);

/// What the whole body or one layer shows.
#[derive(Clone, Default)]
struct Slot {
    state: String,
    /// The tick before the first in which it was shown.
    began: u64,
    /// It ends by itself, so it can also begin again.
    once: bool,
    fade: f64,
    seconds: f64,
}

impl Slot {
    /// As it is after `tick`.
    fn of(library: &Library, animator: &Animator, playing: &Playing, before: Option<&Self>, tick: u64) -> Self {
        let before = before.filter(|before| before.state == playing.state);
        if let Some(before) = before.filter(|before| !before.once || before.seconds <= playing.seconds) {
            return Self { seconds: playing.seconds, ..before.clone() };
        }
        let ends = || library.figures().movement(animator, &playing.state).is_some_and(|movement| movement.once);
        Self {
            state: playing.state.clone(),
            began: tick.saturating_sub((playing.seconds / Tick::DT).round() as u64),
            once: playing.once || ends(),
            fade: playing.fade,
            seconds: playing.seconds,
        }
    }
    fn is(&self, other: &Self) -> bool {
        self.state == other.state && (self.began == other.began || !self.once)
    }
    fn write(&self, out: &mut Vec<u8>, tick: u64) -> Result {
        put(out, self.state.as_bytes())?;
        self.once.write(out)?;
        ((self.fade * 1000.).round().clamp(0., f64::from(u16::MAX)) as u16).write(out)?;
        back(tick, self.began).write(out)
    }
    fn read(bytes: &mut &[u8], tick: u64) -> Result<Self> {
        let state = text(bytes)?;
        let (once, fade) = (bool::read(bytes)?, f64::from(u16::read(bytes)?) / 1000.);
        Ok(Self { state, once, fade, began: tick.saturating_sub(u16::read(bytes)?.into()), seconds: 0. })
    }
}

fn back(now: u64, then: u64) -> u16 {
    u16::try_from(now.saturating_sub(then)).unwrap_or(u16::MAX)
}
fn text(bytes: &mut &[u8]) -> Result<String> {
    String::from_utf8(get(bytes)?.to_vec()).map_err(|_| malformed())
}

/// What a guest cannot see from the place of a figure.
#[derive(Clone, Default)]
struct State {
    /// Nothing for a graph that does not ask for it.
    grounded: Option<bool>,
    crouched: Option<bool>,
    body: Slot,
    layers: BTreeMap<String, Slot>,
}

impl State {
    fn of(library: &Library, animator: &Animator, before: Option<&Self>, tick: u64) -> Option<Self> {
        let slot = |playing: &Playing, before| Slot::of(library, animator, playing, before, tick);
        let switch = |name| animator.parameters.get(name).map(|value: &Parameter| value.is_on());
        let layers = animator.layers.iter().filter_map(|(name, track)| {
            let playing = track.playing.last().filter(|playing| !playing.state.is_empty())?;
            Some((name.clone(), slot(playing, before.and_then(|before| before.layers.get(name)))))
        });
        Some(Self {
            grounded: switch("grounded"),
            crouched: switch("crouched"),
            body: slot(animator.playing.last()?, before.map(|before| &before.body)),
            layers: layers.collect(),
        })
    }
    /// Leave out what no message can hold. Whether there was nothing of that kind.
    fn fits(&mut self) -> bool {
        let is_short = |slot: &Slot| slot.state.len() <= NAME;
        let (count, fits) = (self.layers.len(), is_short(&self.body));
        if !fits {
            self.body = Slot::default();
        }
        self.layers.retain(|name, slot| (1..=NAME).contains(&name.len()) && is_short(slot));
        fits && self.layers.len() == count
    }
    fn is(&self, other: &Self) -> bool {
        (self.grounded, self.crouched) == (other.grounded, other.crouched)
            && self.body.is(&other.body)
            && self.layers.len() == other.layers.len()
            && self.layers.iter().all(|(name, slot)| other.layers.get(name).is_some_and(|other| slot.is(other)))
    }
    /// The state of a layer, or that of the whole body without a name.
    fn on(&self, layer: &str) -> &str {
        let slot = if layer.is_empty() { Some(&self.body) } else { self.layers.get(layer) };
        slot.map_or("", |slot| &slot.state)
    }
}

/// The figure of one root on the host. All guests share it.
pub(super) struct Source {
    figure: Entity,
    now: State,
    told: State,
    /// Since when the guests hear nothing, because it has just left the ground.
    waits: Option<u64>,
    /// The tick of the last change that the guests may know.
    since: u64,
    /// The tick in which they were first told. It names what a guest has.
    pub version: u64,
}

/// Read once after each step. One root shows one figure: its own, or that of its first child with one.
pub(super) fn sources(
    world: &World,
    library: &Library,
    mut before: BTreeMap<Entity, Source>,
    tick: u64,
    is_root: impl Fn(Entity) -> bool,
    faults: &mut Vec<Fault>,
) -> BTreeMap<Entity, Source> {
    let mut now = BTreeMap::new();
    for (figure, animator) in world.all::<Animator>() {
        let Some(root) = root(world, figure, &is_root) else { continue };
        let known = before.remove(&root).filter(|known| known.figure == figure);
        let before = known.as_ref().map(|known| &known.now);
        let Some(mut state) = State::of(library, animator, before, tick) else { continue };
        if !state.fits() {
            let cause = format!(
                "the figure `{}` shows a state or a layer whose name is empty or has more than {NAME} bytes",
                world.label(figure)
            );
            faults.push(Fault::new(cause).fix("use the short names of its graph, because guests do not see this one"));
        }
        if let Some(name) = state.layers.keys().nth(LAYERS).cloned() {
            state.layers.split_off(&name);
            let cause = format!("the figure `{}` shows more than {LAYERS} layers at once", world.label(figure));
            faults.push(Fault::new(cause).fix("use fewer at a time, because guests see only the first by their names"));
        }
        let source = match known {
            Some(known) => known.follows(state, tick),
            None => Source { figure, told: state.clone(), now: state, waits: None, since: tick, version: tick },
        };
        now.insert(root, source);
    }
    now
}

/// The root whose figure this is.
fn root(world: &World, figure: Entity, is_root: impl Fn(Entity) -> bool) -> Option<Entity> {
    let mut above = std::iter::successors(Some(figure), |&e| world.parent(e));
    above.find(|&e| is_root(e)).filter(|&root| speak::figure(world, root) == figure)
}

impl Source {
    fn follows(mut self, now: State, tick: u64) -> Self {
        let leaves = self.told.grounded == Some(true) && now.grounded == Some(false);
        if now.is(&self.told) {
            self.waits = None;
        } else {
            if leaves && self.waits.is_none() {
                self.waits = Some(tick);
            }
            if self.waits.is_none_or(|since| tick - since >= HOLD) {
                self.since = self.waits.take().unwrap_or(tick);
                self.version = tick;
                self.told = now.clone();
            }
        }
        self.now = now;
        self
    }

    /// Everything that a guest has to know of this figure after `tick`, also one who has just come.
    pub fn write(&self, tick: u64) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        back(tick, self.since).write(&mut out)?;
        let switches = [self.told.grounded, self.told.crouched].map(|on| on.map_or(0, |on| 2 + u8::from(on)));
        (switches[0] | switches[1] << 2).write(&mut out)?;
        self.told.body.write(&mut out, tick)?;
        for (name, slot) in &self.told.layers {
            put(&mut out, name.as_bytes())?;
            slot.write(&mut out, tick)?;
        }
        Ok(out)
    }
}

/// From this tick on the host shows this.
#[derive(Clone)]
struct Frame {
    tick: u64,
    /// When the host sent it.
    sent: u64,
    state: Arc<State>,
}

/// What a guest has heard about the figure of one root.
#[derive(Clone, Default)]
pub(super) struct Track(VecDeque<Frame>);

impl Track {
    pub fn read(&mut self, tick: Tick, mut bytes: &[u8]) -> Result {
        let (bytes, sent) = (&mut bytes, tick.0);
        let since = sent.saturating_sub(u16::read(bytes)?.into());
        let switches = u8::read(bytes)?;
        let switch = |at: u8| match switches >> at & 3 {
            0 => Ok(None),
            1 => Err(malformed()),
            on => Ok(Some(on == 3)),
        };
        let mut state = State {
            grounded: switch(0)?,
            crouched: switch(2)?,
            body: Slot::read(bytes, sent)?,
            layers: BTreeMap::new(),
        };
        while !bytes.is_empty() {
            let name = text(bytes)?;
            let full = state.layers.len() == LAYERS;
            if full || name.is_empty() || state.layers.insert(name, Slot::read(bytes, sent)?).is_some() {
                return Err(malformed());
            }
        }
        // As for places. A host that sends the future cannot fill the memory of a guest.
        if self.0.len() == 32 {
            self.0.pop_front();
        }
        let tick = self.0.back().map_or(since, |last| last.tick.max(since));
        self.0.push_back(Frame { tick, sent, state: Arc::new(state) });
        Ok(())
    }
    fn at(&mut self, tick: u64) -> Option<&Frame> {
        let past = self.0.partition_point(|frame| frame.tick <= tick).saturating_sub(1);
        self.0.drain(..past);
        self.0.front()
    }
}

/// How a guest shows a root in this update.
pub(super) struct Move {
    pub id: NetId,
    /// In the world, in metres per second.
    pub velocity: Vec3,
    /// To the right, in degrees per second.
    pub turning: f64,
    pub rotation: Quat,
    /// Its own player moves it here, ahead of all others. Whether it is on the ground, if that is known.
    pub own: Option<Option<bool>>,
}

impl Move {
    pub fn new(id: NetId, rotation: Quat) -> Self {
        Self { id, velocity: Vec3::ZERO, turning: 0., rotation, own: None }
    }
    /// How it gets from one place to another in some ticks.
    pub fn between(mut self, from: (Vec3, Quat), to: (Vec3, Quat), ticks: u64) -> Self {
        let seconds = ticks.max(1) as f64 * Tick::DT;
        let velocity = (to.0 - from.0) / seconds;
        self.velocity = if velocity.length().is_finite() { velocity } else { Vec3::ZERO };
        let [before, after] = [from.1, to.1].map(|turn| {
            let front = turn * Vec3::FORWARD;
            real::atan2(front.x(), -front.z())
        });
        let turn = (after - before + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        self.turning = turn.to_degrees() / seconds;
        self
    }
}

/// What a guest remembers of a figure that it shows.
#[derive(Default)]
pub(super) struct Follower {
    /// The times of its clips after the last update.
    left: Vec<[f64; 3]>,
    /// What the host has shown last, as far as it was taken over.
    applied: Option<Arc<State>>,
    /// Compare with the host once more, because the game has moved the figure since then.
    stale: bool,
    /// The states that the figure of the own player has reached by its graph, and when.
    alone: VecDeque<(String, u64)>,
    /// When the host has last told of something new on each layer, or on the whole body.
    heard: BTreeMap<String, u64>,
    /// The game itself moves the times of its clips.
    pub by_game: bool,
}

fn times(animator: &Animator) -> impl Iterator<Item = [f64; 3]> {
    let layers = animator.layers.values().flat_map(|track| &track.playing);
    animator.playing.iter().chain(layers).map(|playing| [playing.seconds, playing.time, playing.phase])
}

impl Follower {
    /// Whether somebody else has moved the times since the last update. What has just begun does not count.
    fn is_moved(&self, animator: &Animator) -> bool {
        times(animator).any(|now| now != [0.; 3] && !self.left.contains(&now))
    }

    /// Show what the host shows now, as long as this guest does not show it yet. `own` is the tick of its own player.
    fn take(&mut self, library: &Library, animator: &mut Animator, frame: &Frame, shown: u64, own: Option<u64>) {
        let known = self.applied.as_ref().is_some_and(|applied| Arc::ptr_eq(applied, &frame.state));
        if !std::mem::take(&mut self.stale) && known {
            return;
        }
        let before = self.applied.replace(frame.state.clone());
        let mut begins = |slot: &Slot, layer: &str, (shows, clip): (&str, Option<&Playing>)| {
            let known = before
                .as_ref()
                .map(|before| if layer.is_empty() { Some(&before.body) } else { before.layers.get(layer) });
            let known = known.flatten();
            let news = known.is_none_or(|known| !slot.is(known));
            let heard = own.filter(|_| news).and_then(|tick| self.heard.insert(layer.to_owned(), tick));
            // The own player has begun it after the last news, so it is what the host tells of now.
            let ahead = own.zip(heard).zip(clip).is_some_and(|((tick, heard), clip)| {
                clip.seconds < (tick.saturating_sub(heard) as f64 - 0.5) * Tick::DT
            });
            let again = news && !ahead && known.is_some_and(|known| known.state == slot.state);
            again || shows != slot.state
        };
        let body = &frame.state.body;
        // The graph of the own player's figure is ahead of the host. What it has shown already is not shown once more.
        let reached = self.alone.back().is_some_and(|(state, _)| *state == animator.state);
        let given = !reached && before.as_ref().is_some_and(|before| before.body.state == animator.state);
        let seen = own.is_some() && !given && self.alone.iter().any(|(state, _)| *state == body.state);
        // Who sees the figure for the first time has no pose from which it could go over.
        let fades = before.is_some() && !animator.playing.is_empty();
        if !seen && begins(body, "", top(animator, "")) {
            begin(library, animator, "", body, shown, fades);
        }
        for (name, slot) in &frame.state.layers {
            if begins(slot, name, top(animator, name)) {
                begin(library, animator, name, slot, shown, fades);
            }
        }
        for (name, slot) in before.iter().flat_map(|before| &before.layers) {
            let ended = !frame.state.layers.contains_key(name);
            if ended && animator.layers.get(name).is_some_and(|track| track.state == slot.state) {
                animator.stop_on(name, FADE);
            }
        }
    }
}

/// The state of the whole body or a layer, and the clip on top.
fn top<'a>(animator: &'a Animator, layer: &str) -> (&'a str, Option<&'a Playing>) {
    if layer.is_empty() {
        return (&animator.state, animator.playing.last());
    }
    animator.layers.get(layer).map_or(("", None), |track| (&track.state, track.playing.last()))
}

/// The same clip, to change it.
fn last<'a>(animator: &'a mut Animator, layer: &str) -> Option<&'a mut Playing> {
    if layer.is_empty() { animator.playing.last_mut() } else { animator.layers.get_mut(layer)?.playing.last_mut() }
}

/// Begin a state as the host did, in the middle if that was some time ago. If it `fades`, it does so from now on.
fn begin(library: &Library, animator: &mut Animator, layer: &str, slot: &Slot, shown: u64, fades: bool) {
    // The host knows who lies on the ground.
    animator.down = false;
    if layer.is_empty() {
        animator.play_once(&slot.state, slot.fade);
    } else {
        animator.play_once_on(layer, &slot.state, slot.fade);
    }
    // The host tells what comes after it.
    if let Some(playing) = last(animator, layer) {
        (playing.once, playing.then) = (slot.once, None);
    }
    // This update adds one tick.
    let late = shown.saturating_sub(slot.began + 1);
    if late == 0 {
        return;
    }
    let mut world = World::new();
    let copy = world.spawn_unnamed();
    world.insert(copy, animator.clone());
    let figures = BTreeSet::from([copy]);
    let mut after = |ticks: u64| {
        let led = Led { figures: &figures, leaves: &|_, _, _, _| false, wishes: &BTreeMap::new() };
        animate_led(&mut world, &library.figures(), ticks as f64 * Tick::DT, 0, led);
        let caught = world.get::<Animator>(copy).and_then(|copy| top(copy, layer).1.cloned());
        caught.filter(|caught| caught.state == slot.state)
    };
    // From a walk to a run the feet go on from where they are seen, and a recording is chosen by the pose. The delay is
    // in what is seen already, so these have nothing to catch up with.
    let goes_on = fades && after(0).is_some_and(|first| first.phase != 0. || !first.cuts.is_empty());
    let caught = if goes_on { None } else { after(late) };
    let Some(playing) = last(animator, layer) else { return };
    let fade = if playing.fade > 0. { playing.fade } else { FADE };
    if let Some(caught) = caught {
        *playing = caught;
    }
    if fades {
        (playing.seconds, playing.weight, playing.fade) = (0., 0., fade);
    }
}

/// Tell the graph what the host's step tells it, as far as the place and the host show it.
fn tell(library: &Library, animator: &mut Animator, state: Option<&State>, way: &Move, turn: Quat) {
    let figures = library.figures();
    let Some(graph) = figures.graph(&animator.graph) else { return };
    let up = turn * Vec3::UP;
    let along = way.velocity - up * way.velocity.dot(up);
    for (name, first) in &graph.parameters {
        let told = *first == Beginning::Told;
        let value: Parameter = match name.as_str() {
            "speed" => along.length().into(),
            "ahead" if told => along.dot(turn * Vec3::FORWARD).into(),
            "side" if told => along.dot(turn * Vec3::RIGHT).into(),
            "rising" if told => way.velocity.dot(up).into(),
            "turning" if told => way.turning.into(),
            "grounded" => match way.own.flatten().or(state.and_then(|state| state.grounded)) {
                Some(on) => on.into(),
                None => continue,
            },
            "crouched" => match state.and_then(|state| state.crouched) {
                Some(on) => on.into(),
                None => continue,
            },
            _ => continue,
        };
        animator.set(name, value);
    }
}

/// Let the figures of these roots do what the host shows at the tick `shown`, or for the root of the own player, what it
/// has shown last. `tick` is that of this guest. Returns why a figure cannot show it.
pub(super) fn show(
    followers: &mut BTreeMap<Entity, Follower>,
    tracks: &mut BTreeMap<NetId, Track>,
    moves: &BTreeMap<Entity, Move>,
    world: &mut World,
    library: &Library,
    shown: u64,
    tick: u64,
) -> Vec<Fault> {
    let mut faults = Vec::new();
    drop(library.figures_of(world));
    let mut before = std::mem::take(followers);
    let (mut states, mut wishes) = (BTreeMap::new(), BTreeMap::new());
    let figures: Vec<Entity> = world.all::<Animator>().map(|(figure, _)| figure).collect();
    for figure in figures {
        let above = std::iter::successors(Some(figure), |&e| world.parent(e)).find_map(|e| Some((e, moves.get(&e)?)));
        let Some((root, way)) = above else { continue };
        let (own, first) = (way.own.is_some(), speak::figure(world, root) == figure);
        let size = world.global(figure).basis.get_scale();
        let within = world.global(root).basis.get_rotation_quaternion().inverse();
        let turn = way.rotation * within * world.global(figure).basis.get_rotation_quaternion();
        let frame = tracks.get_mut(&way.id).filter(|_| first).and_then(|t| t.at(if own { u64::MAX } else { shown }));
        let Some(animator) = world.get_mut::<Animator>(figure) else { continue };
        let mut follower = before.remove(&figure).unwrap_or_default();
        follower.by_game = follower.is_moved(animator);
        if follower.by_game {
            follower.stale = true;
        } else {
            // A new animator shows nothing yet.
            follower.stale |= animator.playing.is_empty();
            if let Some(frame) = frame {
                follower.take(library, animator, frame, if own { frame.sent } else { shown }, own.then_some(tick));
            }
            tell(library, animator, follower.applied.as_deref(), way, turn);
            if crate::matching::matches(&library.figures(), animator) {
                // It goes on as it is seen to.
                let goes = turn.inverse() * way.velocity;
                let speed = Vec3::new(goes.x / size.x, 0., goes.z / size.z);
                let heading = -way.turning.to_radians();
                if speed.is_finite() && heading.is_finite() {
                    wishes.insert(figure, Wish { speed, heading, path: None });
                }
            }
            states.insert(figure, (follower.applied.clone(), own, animator.state.clone()));
        }
        followers.insert(figure, follower);
    }
    let moving: BTreeSet<Entity> = states.keys().copied().collect();
    // The host tells when a state of its own ends. All others end by the graph, as far as this guest knows what it asks.
    let leaves = |figure: Entity, layer: &str, state: &str, names: &[&str]| {
        let held = states.get(&figure).is_some_and(|(applied, own, _)| {
            !own && applied.as_ref().is_some_and(|applied| applied.on(layer) == state)
        });
        !held && names.iter().all(|name| TOLD.contains(name) && *name != "aim")
    };
    animate_led(world, &library.figures(), Tick::DT, tick, Led { figures: &moving, leaves: &leaves, wishes: &wishes });
    for (figure, follower) in followers {
        let Some(animator) = world.get::<Animator>(*figure) else { continue };
        if !animator.problem.is_empty() {
            let cause =
                format!("the figure `{}` cannot do what the host shows: {}", world.label(*figure), animator.problem);
            faults.push(Fault::new(cause).fix("use the same model, clips and graph on the host and the guest"));
        }
        follower.left.clear();
        follower.left.extend(times(animator));
        if let Some((_, true, before)) = states.get(figure) {
            follower.alone.retain(|(_, reached)| reached + OWN > tick);
            if *before != animator.state {
                follower.alone.push_back((animator.state.clone(), tick));
            }
        }
    }
    faults
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
