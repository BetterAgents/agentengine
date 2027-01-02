//! What an entity remembers about its movement, and how a step changes it.
use crate::body::Sway;
use crate::clip::{Travel, between_times};
use crate::condition::Situation;
use crate::graph::{FADE, Root};
use crate::library::Led;
use crate::machine::{ClipFacts, Machine, Pace, Ready, Way, weights};
use crate::matching::{self, Cut, Why, Wish};
use crate::space::By;
use crate::value::{Beginning, Parameter};
use agentengine_core::math::real;
use agentengine_core::{Quat, Transform3D, Vec3};
use agentengine_reflect::{Component, Reflect, closest};
use agentengine_world::Entity;
use std::collections::BTreeMap;

/// Moves the bones of a model. The model, its clips and the graph are in a [`crate::Library`].
///
/// Write `state` to change what is shown, for example with a tool: `player/animator/state` to `run`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Animator {
    /// The name of a model in the library.
    pub model: String,
    /// The name of a graph in the library. Without one, every clip of the model is a state.
    pub graph: String,
    /// The state or clip that is shown.
    #[reflect(live)]
    pub state: String,
    /// Seconds that a change takes when `state` is written.
    #[reflect(min = 0)]
    pub fade: f64,
    /// 0 stands still, 2 is twice as fast.
    #[reflect(min = 0)]
    pub speed: f64,
    /// What the conditions of the graph look at.
    pub parameters: BTreeMap<String, Parameter>,
    /// Movements of a part of the body on top.
    pub layers: BTreeMap<String, Track>,
    /// Where hands, feet and eyes should go, by the name of the bone.
    pub goals: BTreeMap<String, Goal>,
    /// What is shown now, and what fades away below it.
    #[reflect(memory)]
    pub playing: Vec<Playing>,
    /// The events of the last step, such as `footstep`. A rule may read them before the next one, so
    /// they are saved, and so is `moved`.
    pub fired: Vec<String>,
    /// How far clips with `root = "move"` have moved the entity in the last step, in its own space.
    pub moved: Vec3,
    /// The windows of clips that are open, such as `hit` while a blow can hit. See [`is_in`](Self::is_in).
    #[reflect(added)]
    pub open: Vec<String>,
    /// Steps for which it still stands frozen.
    #[reflect(added, live)]
    pub paused: u32,
    /// It lies there, because its state `stays`. Only [`stand_up`](Self::stand_up) helps.
    #[reflect(added)]
    pub down: bool,
    /// How it gives way to a blow at the moment.
    #[reflect(added, memory)]
    pub sway: Option<Sway>,
    /// Hands that hold on to what another bone carries, by the name of the bone. Written by things that are
    /// [`crate::Attached`] with a `second` hand.
    #[reflect(added, memory)]
    pub grips: BTreeMap<String, Grip>,
    /// Where it looked in the last step, in radians to the left. For a graph that wants to be told `turning`.
    #[reflect(added, memory)]
    pub heading: Option<f64>,
    /// How high its collider was at most. For a graph that wants to be told whether it is `crouched`.
    #[reflect(added, memory)]
    pub tallest: Option<f64>,
    /// What it does in water, on a ladder, a wall or a ledge. Written by what moves it, over all states of the graph.
    #[reflect(added, memory)]
    pub traversal: Option<Box<crate::Traversal>>,
    /// Why it does not do what it should, or empty.
    #[reflect(transient)]
    pub problem: String,
}

/// The states of one layer.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Track {
    /// The state or clip that is shown, or empty for none.
    pub state: String,
    #[reflect(memory)]
    pub playing: Vec<Playing>,
}

/// A state that is shown.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Playing {
    pub state: String,
    /// Seconds since it began.
    pub seconds: f64,
    /// Seconds in which it covers what was shown before.
    pub fade: f64,
    /// Seconds of its clip that have been played.
    pub time: f64,
    /// Where walking and running are in their cycle, from 0 to 1.
    #[reflect(max = 1)]
    pub phase: f64,
    /// It ends instead of beginning again, whatever the graph says.
    pub once: bool,
    /// Where to go when it ends.
    pub then: Option<String>,
    /// Where it is in its blend space. It follows the parameters with a short delay.
    pub at: [f64; 2],
    /// How much of it can be seen, from 0 to 1.
    pub weight: f64,
    /// How far the hips are turned to the left, in radians, so that the steps go where the figure goes.
    #[reflect(added)]
    pub warp: f64,
    /// Frames chosen by a matching state, oldest first.
    #[reflect(added)]
    pub cuts: Vec<Cut>,
}

impl Default for Playing {
    fn default() -> Self {
        Self {
            state: String::new(),
            seconds: 0.0,
            fade: 0.0,
            time: 0.0,
            phase: 0.0,
            once: false,
            then: None,
            at: [0.0; 2],
            weight: 0.0,
            warp: 0.0,
            cuts: Vec::new(),
        }
    }
}

/// Where a bone should go.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Goal {
    /// In the world, in metres.
    pub target: Vec3,
    pub kind: GoalKind,
    /// The rotation of the bone in the world, or as the clip has it.
    pub rotation: Option<Quat>,
    /// The direction in the world into which the elbow or knee points, or as the clip has it.
    pub bend: Option<Vec3>,
    /// How many bones above take part: 2 for an arm or a leg, more for a tail or a rope. 0 finds the arm or the leg by
    /// the names of the bones, for a hand with a wrist above it.
    #[reflect(max = 64)]
    pub bones: u32,
    /// 1 to reach it, 0 to let go.
    #[reflect(min = 0, max = 1)]
    pub weight: f64,
    /// The part of the weight that is reached by now. It changes within `fade` seconds.
    #[reflect(memory)]
    pub now: f64,
    #[reflect(min = 0)]
    pub fade: f64,
}

/// A hand that holds on to what another bone carries.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Grip {
    pub on: String,
    /// In the space of that bone.
    pub at: Vec3,
    /// The rotation of the hand in the space of that bone, or as the clip has it.
    pub rotation: Option<Quat>,
    /// How firmly it holds, up to 1. It changes within 0.15 seconds.
    pub now: f64,
    pub weight: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum GoalKind {
    /// Bring the bone to the target.
    #[default]
    Reach,
    /// Turn the front of the bone to the target, with some help of the two bones above.
    Look,
}

impl Default for Goal {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            kind: GoalKind::Reach,
            rotation: None,
            bend: None,
            bones: 2,
            weight: 1.0,
            now: 0.0,
            fade: FADE,
        }
    }
}

impl Default for Animator {
    fn default() -> Self {
        Self {
            model: String::new(),
            graph: String::new(),
            state: String::new(),
            fade: FADE,
            speed: 1.0,
            parameters: BTreeMap::new(),
            layers: BTreeMap::new(),
            goals: BTreeMap::new(),
            playing: Vec::new(),
            fired: Vec::new(),
            moved: Vec3::ZERO,
            open: Vec::new(),
            paused: 0,
            down: false,
            sway: None,
            grips: BTreeMap::new(),
            heading: None,
            tallest: None,
            traversal: None,
            problem: String::new(),
        }
    }
}

impl Animator {
    /// For a model of the library, standing as it was made.
    pub fn new(model: impl Into<String>) -> Self {
        Self { model: model.into(), ..Self::default() }
    }

    /// Show a clip from the start.
    pub fn playing(model: impl Into<String>, clip: impl Into<String>) -> Self {
        Self { model: model.into(), state: clip.into(), ..Self::default() }
    }

    /// Move by a graph of the library.
    pub fn with_graph(model: impl Into<String>, graph: impl Into<String>) -> Self {
        Self { model: model.into(), graph: graph.into(), ..Self::default() }
    }

    /// Change to a clip or state within `fade` seconds. If it is shown already, it goes on, so this can be
    /// called in every step for what lasts. A state that the graph leaves by itself, such as a call or a jump, would
    /// begin again and again then: call it once.
    pub fn play(&mut self, state: &str, fade: f64) -> &mut Self {
        if self.state != state && !self.down {
            push(&mut self.playing, Playing { state: state.into(), fade, ..Playing::default() });
            self.state = state.into();
        }
        self
    }

    /// Play a clip from its start to its end, then go back to what was shown before, or to the start of the graph if that
    /// was nothing. After a state that `stays`, such as death, nobody goes back before [`stand_up`](Self::stand_up).
    pub fn play_once(&mut self, state: &str, fade: f64) -> &mut Self {
        if self.down {
            return self;
        }
        // The one before may be on its way back itself.
        let before = match self.playing.last() {
            Some(Playing { once: true, then: Some(then), .. }) => then.clone(),
            _ => self.state.clone(),
        };
        let next = Playing { state: state.into(), fade, once: true, then: Some(before), ..Playing::default() };
        push(&mut self.playing, next);
        self.state = state.into();
        self
    }

    /// The same for a part of the body. `layer` is one of the graph, or the name of a bone: that bone and
    /// all below it move.
    pub fn play_on(&mut self, layer: &str, state: &str, fade: f64) -> &mut Self {
        if self.down {
            return self;
        }
        let track = self.layers.entry(layer.into()).or_default();
        if track.state != state {
            push(&mut track.playing, Playing { state: state.into(), fade, ..Playing::default() });
            track.state = state.into();
        }
        self
    }

    /// Play a clip once with a part of the body, such as a wave.
    pub fn play_once_on(&mut self, layer: &str, state: &str, fade: f64) -> &mut Self {
        if self.down {
            return self;
        }
        let track = self.layers.entry(layer.into()).or_default();
        let then = Some(String::new());
        push(&mut track.playing, Playing { state: state.into(), fade, once: true, then, ..Playing::default() });
        track.state = state.into();
        self
    }

    /// End what a part of the body does.
    pub fn stop_on(&mut self, layer: &str, fade: f64) -> &mut Self {
        self.play_on(layer, "", fade)
    }

    /// Tell the graph something: `animator.set("speed", 3.0).set("grounded", true)`.
    pub fn set(&mut self, parameter: &str, value: impl Into<Parameter>) -> &mut Self {
        let value = value.into();
        match self.parameters.get_mut(parameter) {
            Some(known) => *known = value,
            None => drop(self.parameters.insert(parameter.into(), value)),
        }
        self
    }

    /// Switch a parameter on for the next step only.
    pub fn trigger(&mut self, parameter: &str) -> &mut Self {
        self.set(parameter, true)
    }

    /// Bring a hand, a foot or the end of a tail to a point in the world. Call it in each step for a target
    /// that moves.
    pub fn reach(&mut self, bone: &str, target: Vec3) -> &mut Goal {
        self.goal(bone, target, GoalKind::Reach)
    }

    /// Let a head look at a point in the world.
    pub fn look_at(&mut self, bone: &str, target: Vec3) -> &mut Goal {
        self.goal(bone, target, GoalKind::Look)
    }

    fn goal(&mut self, bone: &str, target: Vec3, kind: GoalKind) -> &mut Goal {
        let goal = self.goals.entry(bone.into()).or_default();
        (goal.target, goal.kind, goal.weight) = (target, kind, 1.0);
        goal
    }

    /// Give a bone back to the clip.
    pub fn release(&mut self, bone: &str) -> &mut Self {
        self.goals.entry(bone.into()).and_modify(|goal| goal.weight = 0.0);
        self
    }

    /// Whether a window of a clip is open, such as `hit` while a blow can hit, or `cancel` when it may be cut short.
    /// The graph gives them their times: `[clips.strike] windows = { hit = [0.3, 0.45] }`.
    pub fn is_in(&self, window: &str) -> bool {
        self.open.iter().any(|open| open == window)
    }

    /// Whether the body or a layer is in this state, or a window of this name is open.
    pub fn does(&self, name: &str) -> bool {
        self.is_in(name) || self.state == name || self.layers.values().any(|layer| layer.state == name)
    }

    /// Stand frozen for some steps, so that a hit is felt: 3 to 8 are usual, for both who hits and who is hit. The
    /// character of the figure stands still too. A longer pause that runs already goes on.
    pub fn pause(&mut self, steps: u32) -> &mut Self {
        self.paused = self.paused.max(steps);
        self
    }

    /// Give way to a blow: `way` is where it pushes in the world, and with a `strength` of 1 the chest swings out by
    /// 25 degrees. It goes on top of whatever the figure does, and blows add up.
    pub fn flinch(&mut self, way: Vec3, strength: f64) -> &mut Self {
        if !self.down && strength.is_finite() && way.is_finite() {
            self.sway.get_or_insert_default().push(way, strength.clamp(0.0, 4.0));
        }
        self
    }

    /// Go on after a state that `stays`, such as death.
    pub fn stand_up(&mut self, state: &str, fade: f64) -> &mut Self {
        self.down = false;
        self.play(state, fade)
    }

    /// Whether an event has happened in the last step.
    pub fn has_fired(&self, event: &str) -> bool {
        self.fired.iter().any(|fired| fired == event)
    }

    /// What the whole body shows, or nothing yet.
    pub fn current(&self) -> Option<&Playing> {
        self.playing.last()
    }
}

/// So many states at once are a sign of a state that is written in every step.
const MOST: usize = 6;

fn push(playing: &mut Vec<Playing>, next: Playing) {
    if playing.capacity() == 0 {
        // Room for two changes in a row. If more are needed, doubling it reaches MOST.
        playing.reserve_exact(3);
    }
    if playing.len() >= MOST {
        playing.remove(0);
    }
    playing.push(next);
}

#[test]
fn rapid_changes_keep_the_newest_states_in_order() {
    let mut animator = Animator::new("person");
    for state in 0..10 {
        animator.play(&state.to_string(), 0.2);
    }
    let kept: Vec<_> = animator.playing.iter().map(|playing| playing.state.as_str()).collect();
    assert_eq!(kept, ["4", "5", "6", "7", "8", "9"]);
}

/// How visible an entry is above those before it.
pub(crate) fn cover(playing: &Playing) -> f64 {
    let part = if playing.fade > 0.0 { (playing.seconds / playing.fade).min(1.0) } else { 1.0 };
    part * part * (3.0 - 2.0 * part)
}

/// What the clips of a state do at a moment.
#[derive(Debug)]
pub(crate) struct Mix {
    /// Clips with their weights, which add up to 1.
    pub clips: Vec<(usize, f64)>,
    /// How much of the cycle passes in a second.
    pub cycles: f64,
    /// Seconds from start to end.
    pub length: f64,
    /// How far the steps should go to the left of where the clips take them, in radians.
    pub warp: f64,
}

/// To the left of the front, in radians, for a way to the right and to the front.
fn leftward([side, ahead]: [f64; 2]) -> f64 {
    real::atan2(-side, ahead)
}

/// Hips do not turn further away from the chest than this.
const TWIST: f64 = 1.1;

pub(crate) fn mix(machine: &Machine, state: &Ready, at: [f64; 2], pace: Option<Pace>) -> Mix {
    let mut clips = Vec::with_capacity(4);
    weights(&state.clips, at, state.blend_y.is_some(), &mut clips);
    let (mut steps, mut cycles, mut stride, mut length) = (0.0, 0.0, 0.0, 1e-3f64);
    let mut way = [0.0; 2];
    for (clip, weight) in &clips {
        let facts = &machine.clips[*clip];
        if facts.gait {
            steps += weight;
            cycles += weight / facts.length;
        }
        stride += weight * facts.pace.unwrap_or(0.0) * facts.length;
        let own = facts.way.unwrap_or_default();
        way = [0, 1].map(|k| way[k] + weight * own[k] * facts.length);
        length = length.max(facts.length);
    }
    let mut mix = Mix { clips, cycles: if steps > 0.0 { cycles / steps } else { 1.0 / length }, length, warp: 0.0 };
    // Beyond the limits a figure looks hasty or asleep, and a foot that slides is the lesser evil.
    match pace {
        Some(Pace::Speed(pace)) => {
            let natural = stride * mix.cycles;
            if natural > 0.05 {
                mix.cycles *= (pace.abs() / natural).clamp(0.4, 2.0);
            }
        }
        // Feet that move together add up their ways, so the mixture walks along the sum.
        Some(Pace::Way(wanted)) => {
            let long = |[x, y]: [f64; 2]| (x * x + y * y).sqrt();
            let (natural, speed) = (long(way) * mix.cycles, long(wanted));
            if natural > 0.02 {
                mix.cycles *= (speed / natural).clamp(0.4, 2.5);
                let angle = leftward(wanted) - leftward(way);
                let angle = (angle + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
                // Whoever turns round goes the other way in a moment. Who hardly moves has no direction.
                if angle.abs() < 2.2 {
                    mix.warp = angle.clamp(-TWIST, TWIST) * (speed / 0.3).min(1.0);
                }
            }
        }
        None => {}
    }
    mix
}

impl Playing {
    /// The second of a clip that is shown. `ends` is for a state that does not repeat. Before 0 it waits.
    pub(crate) fn second(&self, facts: &ClipFacts, ends: bool) -> f64 {
        let length = facts.length;
        match (facts.gait, ends) {
            (true, false) if facts.shift != 0.0 => (self.phase + facts.shift).fract() * length,
            (true, _) => self.phase.max(0.) * length,
            (false, true) => self.time.min(length).max(0.),
            (false, false) => self.time % length,
        }
    }

    pub(crate) fn target(&self, machine: &Machine, state: &Ready, given: &BTreeMap<String, Parameter>) -> [f64; 2] {
        [&state.blend, &state.blend_y].map(|name| name.as_ref().map_or(0.0, |name| machine.parameter(name, given)))
    }
}

/// One layer during a step.
struct Slot<'a> {
    /// Empty for the whole body.
    layer: &'a str,
    state: &'a mut String,
    playing: &'a mut Vec<Playing>,
}

impl Animator {
    /// Let some time pass. Returns how far root motion moves the entity, in its own space. The flag is a timed handover
    /// on the base track. The place for `why` is filled if the base searches among recordings.
    pub(crate) fn step(
        &mut self,
        machine: &Machine,
        mut time: Passed<'_>,
        why: Option<&mut Option<Why>>,
    ) -> (Travel, bool) {
        self.fired.clear();
        self.problem.clear();
        if self.paused > 0 {
            self.paused -= 1;
            self.moved = Vec3::ZERO;
            return (Travel::default(), false);
        }
        let mut problem = String::new();
        for (name, first) in &machine.graph.parameters {
            if !self.parameters.contains_key(name) {
                let value = if let Beginning::Value(value) = first { *value } else { Parameter::Switch(false) };
                self.parameters.insert(name.clone(), value);
            }
        }
        if !machine.graph.parameters.is_empty() {
            if let Some(name) = self.parameters.keys().find(|name| !machine.graph.parameters.contains_key(*name)) {
                let advice = closest(name, machine.graph.parameters.keys().map(String::as_str));
                problem = format!("the graph has no parameter `{name}`: {advice}");
            }
        }
        if self.state.is_empty() && self.playing.is_empty() {
            self.state.clone_from(&machine.start);
        }
        // Who did something once before showing anything at all goes back to where its graph begins.
        for back in self.playing.iter_mut().filter_map(|playing| playing.then.as_mut()).filter(|then| then.is_empty()) {
            back.clone_from(&machine.start);
        }
        for (name, layer) in &machine.layers {
            if !self.layers.contains_key(name) {
                self.layers.insert(name.clone(), Track { state: layer.start.clone(), playing: Vec::new() });
            }
        }

        let (fade, seconds) = (self.fade, time.seconds);
        let before = std::mem::take(&mut self.open);
        let mut told = Told {
            fired: &mut self.fired,
            open: &mut self.open,
            before: &before,
            problem: &mut problem,
            limp: false,
            phase: None,
            why,
        };
        let given = &self.parameters;
        let mut slot = Slot { layer: "", state: &mut self.state, playing: &mut self.playing };
        let travel = slot.step(machine, given, fade, time, &mut told);
        self.down = machine.find(&self.state).is_some_and(|state| machine.states[state].stays);
        // A gait on a layer follows the feet of the matched base, including a change of clip.
        time.phase = told.phase;
        told.why = None;
        // Only the base can hand the figure over, even when a bone plays a base state.
        let limp = told.limp;
        for (name, track) in &mut self.layers {
            let waits = machine.layers.get(name).is_some_and(|layer| !layer.during.is_empty());
            if self.down && !track.state.is_empty() && !waits {
                push(&mut track.playing, Playing { fade: FADE, ..Playing::default() });
                track.state.clear();
            }
            let mut slot = Slot { layer: name, state: &mut track.state, playing: &mut track.playing };
            slot.step(machine, given, fade, time, &mut told);
        }
        for closed in before.iter().filter(|window| !self.open.contains(window)) {
            self.fired.push(format!("{closed}.end"));
        }
        // What nobody defined stays only while it does something.
        self.layers.retain(|name, track| {
            machine.layers.contains_key(name) || !(track.state.is_empty() && track.playing.len() <= 1)
        });
        for (name, _) in machine.graph.parameters.iter().filter(|(_, first)| **first == Beginning::Trigger) {
            self.parameters.get_mut(name).into_iter().for_each(|trigger| *trigger = Parameter::Switch(false));
        }

        for goal in self.goals.values_mut() {
            if self.down {
                goal.weight = 0.0;
            }
            let step = if goal.fade > 0.0 { seconds / goal.fade } else { 1.0 };
            goal.now += (goal.weight - goal.now).clamp(-step, step);
        }
        self.goals.retain(|_, goal| goal.weight > 0.0 || goal.now > 0.0);
        for grip in self.grips.values_mut() {
            let wanted = if self.down { 0.0 } else { grip.weight };
            grip.now += (wanted - grip.now).clamp(-seconds / 0.15, seconds / 0.15);
        }
        self.grips.retain(|_, grip| grip.weight > 0.0 || grip.now > 0.0);
        if self.sway.as_mut().is_some_and(|sway| !sway.step(seconds)) {
            self.sway = None;
        }
        self.moved = travel.distance;
        self.problem = problem;
        (travel, limp)
    }
}

/// How much time passes in a step.
#[derive(Clone, Copy)]
pub(crate) struct Passed<'a> {
    pub seconds: f64,
    /// For the clips, which can run faster.
    pub clip: f64,
    pub size: f64,
    pub entity: Entity,
    pub tick: u64,
    pub wish: Option<&'a Wish>,
    /// The wish comes from a body or from another computer, which say it anew in each tick and never quite the same.
    pub body: bool,
    pub led: Option<Led<'a>>,
    /// Stride interval of a matched base, for the layers above it.
    pub phase: Option<[f64; 2]>,
}

impl<'a> Passed<'a> {
    pub fn new(
        animator: &Animator,
        seconds: f64,
        size: f64,
        entity: Entity,
        tick: u64,
        wish: Option<&'a Wish>,
        body: bool,
    ) -> Self {
        Self { seconds, clip: seconds * animator.speed, size, entity, tick, wish, body, led: None, phase: None }
    }
}

/// What a step has to say.
pub(crate) struct Told<'a> {
    pub fired: &'a mut Vec<String>,
    pub open: &'a mut Vec<String>,
    /// The windows that were open before.
    pub before: &'a [String],
    pub problem: &'a mut String,
    pub limp: bool,
    /// A cut skips to the first of these phases without playing the intervening events.
    pub phase: Option<[f64; 2]>,
    /// For somebody who asks why the base plays this frame of a recording.
    pub why: Option<&'a mut Option<Why>>,
}

impl Slot<'_> {
    fn step(
        &mut self,
        machine: &Machine,
        given: &BTreeMap<String, Parameter>,
        fade: f64,
        time: Passed<'_>,
        told: &mut Told,
    ) -> Travel {
        let Passed { seconds, clip: passed, size, .. } = time;
        // Somebody wrote the state.
        if self.playing.last().is_none_or(|last| last.state != *self.state) {
            let fade = if self.playing.is_empty() && self.layer.is_empty() { 0.0 } else { fade };
            if !(self.playing.is_empty() && self.state.is_empty()) {
                push(self.playing, Playing { state: self.state.clone(), fade, ..Playing::default() });
            }
        }
        for playing in &mut *self.playing {
            let name = &playing.state;
            if name.is_empty() {
                continue;
            }
            let Some(index) = machine.find(name) else {
                if told.problem.is_empty() {
                    *told.problem = format!("there is no state or clip `{name}`: {}", machine.advice(name));
                }
                // An outgoing state may have disappeared in the same edit that changed the incoming one.
                continue;
            };
            if !playing.cuts.is_empty() && machine.states[index].matching.is_none() {
                // A reloaded graph kept the state name but replaced its matching table with ordinary clips.
                // The old wish and path identity mean nothing in the new blend space.
                playing.cuts.clear();
                playing.at = playing.target(machine, &machine.states[index], given);
                (playing.time, playing.phase, playing.warp) = (0., 0., 0.);
            }
        }
        if !self.layer.is_empty() && machine.mask(self.layer).is_none() && !machine.layers.contains_key(self.layer) {
            let advice = machine.rig.skeleton.advice(self.layer);
            *told.problem = format!("there is no layer or bone `{}`: {advice}", self.layer);
        }
        self.change(machine, given, time, told.before);
        // One foot stays before the other in a change from walking to running.
        let gaits = |playing: &Playing| {
            let state = machine.find(&playing.state).map(|state| &machine.states[state]);
            !playing.cuts.is_empty()
                || state.is_some_and(|state| state.clips.iter().any(|(clip, _)| machine.clips[*clip].gait))
        };
        for i in 1..self.playing.len() {
            let next = &self.playing[i];
            if next.seconds == 0.0 && next.phase == 0.0 && !next.once && gaits(next) && gaits(&self.playing[i - 1]) {
                self.playing[i].phase = self.playing[i - 1].phase;
            }
        }

        let count = self.playing.len();
        let mut travel = Travel::default();
        let mut recorded = None;
        let mut visible = 1.0;
        for (i, playing) in self.playing.iter_mut().enumerate().rev() {
            let fresh = playing.seconds == 0.0;
            playing.seconds += seconds;
            let own = if i == 0 && self.layer.is_empty() { 1.0 } else { cover(playing) };
            playing.weight = visible * own;
            visible *= 1.0 - own;
            let Some(state) = machine.find(&playing.state).map(|state| &machine.states[state]) else { continue };
            if let Some(matched) = &state.matching {
                let events = (i + 1 == count).then_some(&mut *told);
                // What fades out no longer moves the body that carries the figure.
                let mut left = Travel::default();
                let travel = if time.body && i + 1 != count { &mut left } else { recorded.get_or_insert_default() };
                matching::step(machine, matched, playing, given, time, events, travel);
                continue;
            }
            let target = playing.target(machine, state, given);
            if fresh {
                playing.at = target;
            } else {
                // A jump of a parameter is no jump of the figure.
                let near = 1.0 - real::exp(-seconds / 0.08);
                playing.at = [0, 1].map(|k| playing.at[k] + (target[k] - playing.at[k]) * near);
            }
            let mix = mix(machine, state, playing.at, machine.pace(state, given, size));
            // Hips are heavier than a wish.
            let near = if fresh { 1.0 } else { 1.0 - real::exp(-seconds / 0.06) };
            playing.warp += (mix.warp - playing.warp) * near;
            let ends = playing.once || state.once;
            let (from_time, mut from_phase) = (playing.time, playing.phase);
            playing.time += passed * state.speed;
            playing.phase += passed * state.speed * mix.cycles;
            if ends {
                playing.phase = playing.phase.min(1.0);
            } else if let Some([from, phase]) =
                time.phase.filter(|_| mix.clips.iter().any(|(i, _)| machine.clips[*i].gait))
            {
                from_phase = from.rem_euclid(1.);
                playing.phase = phase.rem_euclid(1.);
            } else {
                playing.phase -= playing.phase.floor();
            }

            let now = |facts: &ClipFacts, time: f64, phase: f64| {
                let moment = Playing { time, phase, ..Playing::default() };
                moment.second(facts, ends) as f32
            };
            if i + 1 == count {
                let heaviest = mix.clips.iter().fold((usize::MAX, 0.0), |a, b| if b.1 > a.1 { *b } else { a }).0;
                if let Some(facts) = machine.clips.get(heaviest) {
                    let strides = time.phase.filter(|_| !ends && facts.gait);
                    let begins = if from_time < 0.0 {
                        playing.time >= 0.0
                    } else {
                        fresh && strides.is_none() && from_time == 0.0 && from_phase == 0.0
                    };
                    let first = if begins { -1.0 } else { now(facts, from_time, from_phase) };
                    let last = now(facts, playing.time, playing.phase);
                    if self.layer.is_empty()
                        && let Some(at) = state.limp
                        && (0.0..=facts.length as f32).contains(&(at as f32))
                    {
                        // Equal endpoints can still enclose a whole cycle.
                        // Gaits keep phase together even across clips of different lengths.
                        let elapsed = passed * state.speed;
                        let cycle = if facts.gait { elapsed * mix.cycles >= 1. } else { elapsed >= facts.length };
                        let at = at as f32;
                        told.limp = (!ends && cycle)
                            || if first > last { first < at || at <= last } else { first < at && at <= last };
                    }
                    let began = told.fired.len();
                    let mut hear = |a, b| {
                        told.fired.extend(between_times(&facts.events, a, b).map(|event| event.name.clone()));
                    };
                    let wraps =
                        strides.map_or(0, |[a, b]| ((b + facts.shift).floor() - (a + facts.shift).floor()) as usize);
                    if wraps == 0 {
                        hear(first, last);
                    } else if !facts.events.is_empty() {
                        hear(first, f32::INFINITY);
                        for _ in 1..wraps {
                            hear(-1., f32::INFINITY);
                        }
                        hear(-1., last);
                    }
                    for (window, from, to) in &facts.windows {
                        if (*from..*to).contains(&last) {
                            told.open.push(window.clone());
                        } else if told.fired[began..].contains(window) && !told.before.contains(window) {
                            // Shorter than a step: it has ended already.
                            told.fired.push(format!("{window}.end"));
                        }
                    }
                }
            }
            for (clip, weight) in &mix.clips {
                let facts = &machine.clips[*clip];
                if facts.root == Root::Move {
                    let (a, b) = (now(facts, from_time, from_phase), now(facts, playing.time, playing.phase));
                    let part = facts.travel.between(a, b, facts.length as f32);
                    let weight = (weight * playing.weight) as f32;
                    travel.distance += part.distance.by(weight * machine.graph.figure.scale as f32);
                    travel.turn += part.turn * weight;
                }
            }
        }
        if machine.graph.figure.turn != 0.0 {
            let turn = Quat::from_axis_angle(Vec3::UP, machine.graph.figure.turn.to_radians());
            travel.distance = crate::space::turn(turn, travel.distance);
        }
        // Recorded paths are already in metres, facing -Z. Only authored keys needed
        // the model's conversion of units and axes above.
        if let Some(recorded) = recorded {
            travel.distance += recorded.distance;
            travel.turn += recorded.turn;
        }
        // What is covered completely can go.
        if let Some(last) = self.playing.iter().rposition(|playing| cover(playing) >= 1.0) {
            self.playing.drain(..last);
        }
        travel
    }

    /// Follow the ways out of the current state.
    fn change(&mut self, machine: &Machine, given: &BTreeMap<String, Parameter>, time: Passed<'_>, open: &[String]) {
        let Some(current) = self.playing.last() else { return self.leave_nothing(machine, given, time) };
        let size = time.size;
        let index = machine.find(&current.state);
        let ready = index.map(|index| &machine.states[index]);
        let (mut left, mut finished, mut once) = (f64::INFINITY, false, current.once);
        let mut then = current.then.clone();
        if let Some(state) = ready {
            once |= state.once;
            left = if let Some(matched) = &state.matching {
                matching::left(matched, current)
            } else {
                let mix = mix(machine, state, current.at, machine.pace(state, given, size));
                let is_gait = mix.clips.iter().any(|(clip, _)| machine.clips[*clip].gait);
                if is_gait && once { (1.0 - current.phase) / mix.cycles } else { mix.length - current.time }
            };
            finished = left <= 1e-9;
            then = then.or(state.then.clone());
        }
        let now = Situation { parameters: given, time: current.seconds, finished, open };
        let stays = ready.is_some_and(|state| state.stays);
        // Whoever lies on the ground does not go back to what `play_once` has found, only where the graph says.
        if stays {
            then = ready.and_then(|state| state.then.clone());
        }
        let way = machine.ways.iter().filter(|way| way.layer == self.layer).find(|way| {
            let leaves = way.from.is_empty() && !stays || index.is_some_and(|index| way.from.contains(&index));
            leaves && (way.again || way.to != current.state) && way.when.holds(&now) && self.may(way, machine, time)
        });
        if let Some(way) = way {
            return self.go(&way.to, way.fade);
        }
        // Begin the change early, so that it is complete at the end.
        if let Some(then) = then.filter(|_| once && current.seconds > 0.0) {
            let speed = ready.map_or(1.0, |state| state.speed).max(1e-3);
            if left / speed <= FADE {
                self.go(&then, FADE);
            }
        }
    }

    /// A layer that has never shown anything can still begin.
    fn leave_nothing(&mut self, machine: &Machine, given: &BTreeMap<String, Parameter>, time: Passed<'_>) {
        let now = Situation { parameters: given, time: 0.0, finished: false, open: &[] };
        let mut ways = machine.ways.iter().filter(|way| way.layer == self.layer && way.from.is_empty());
        if let Some(way) = ways.find(|way| !way.to.is_empty() && way.when.holds(&now) && self.may(way, machine, time)) {
            self.go(&way.to, way.fade);
        }
    }

    /// Whether whoever leads this figure lets it go this way by itself.
    fn may(&self, way: &Way, machine: &Machine, time: Passed<'_>) -> bool {
        time.led.is_none_or(|led| {
            let mut names = Vec::new();
            way.when.names(&mut names);
            names.retain(|name| machine.graph.parameters.contains_key(*name));
            (led.leaves)(time.entity, self.layer, self.state.as_str(), &names)
        })
    }

    fn go(&mut self, to: &str, fade: f64) {
        push(self.playing, Playing { state: to.to_owned(), fade, ..Playing::default() });
        *self.state = to.to_owned();
    }
}

impl Travel {
    pub fn is_still(&self) -> bool {
        *self == Self::default()
    }

    /// Where the figure is at a second of its clip.
    pub fn at(&self, second: f32, length: f32) -> Transform3D {
        let part = second / length;
        let turn = Quat::from_axis_angle(Vec3::UP, f64::from(self.turn * part));
        Transform3D { basis: turn.into(), origin: self.distance.by(part) }
    }

    /// The way between two seconds, seen from the first. The clip may have begun again in between.
    fn between(&self, from: f32, to: f32, length: f32) -> Self {
        let way = |from: f32, to: f32| {
            let back = Quat::from_axis_angle(Vec3::UP, f64::from(-self.turn * from / length));
            crate::space::turn(back, self.distance.by((to - from) / length))
        };
        if from <= to {
            return Self { distance: way(from, to), turn: self.turn * (to - from) / length };
        }
        let turned = self.turn * (length - from) / length;
        let rest = crate::space::turn(Quat::from_axis_angle(Vec3::UP, turned.into()), way(0.0, to));
        Self { distance: way(from, length) + rest, turn: turned + self.turn * to / length }
    }
}
