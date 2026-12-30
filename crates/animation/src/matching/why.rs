//! What a figure wants, what it plays, and why. Nothing here changes the figure.
use super::search::HZ;
use super::speeds::Aim;
use super::{Lead, Matched, Motions, Wish};
use crate::library::Library;
use crate::machine::Machine;
use crate::overlay::{BONE, GOAL, Overlay};
use crate::space::By;
use crate::{Animator, Build, animator};
use agentengine_core::{Tick, Vec3};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;
use std::fmt::{self, Display};

/// A frame with what it costs to go on from there. 1 is a feature that is one spread away.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub clip: String,
    pub second: f64,
    /// For the feet, the hips, the path and the heading, in that order. Playing a step quicker or slower than it was
    /// recorded counts for the path.
    pub parts: [f64; 4],
}

/// What became of the best frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    #[default]
    Taken,
    /// It is the one that is played already.
    Playing,
    /// The one that is played costs more, but by no more than `feel`.
    Feel,
    /// The step has not played for a second, and the best frame gets hardly closer to the wish.
    Second,
    /// The figure comes to rest already.
    Stopping,
}

/// One search: the best frame and what was done.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Why {
    /// In the size of the recordings.
    pub wish: Wish,
    /// What was played until then.
    pub playing: Option<Choice>,
    pub best: Choice,
    pub verdict: Verdict,
}

const GROUPS: [&str; 4] = ["feet", "hips", "path", "heading"];

impl Choice {
    pub fn cost(&self) -> f64 {
        self.parts.iter().sum()
    }
}

impl Why {
    /// The group that speaks most for the best frame, compared with what was played.
    pub fn decided(&self) -> Option<&'static str> {
        let rival = self.playing.as_ref().filter(|other| **other != self.best)?;
        let lead = |k: usize| rival.parts[k] - self.best.parts[k];
        // The first of equals.
        Some(GROUPS[(1..4).fold(0, |most, k| if lead(k) > lead(most) { k } else { most })])
    }
}

impl Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (at, heading) = self.wish.path.map_or((self.wish.speed, self.wish.heading), |path| path[2]);
        let how = if self.wish.path.is_some() { "in a second along its path" } else { "m/s" };
        let (ahead, turned) = (0. - at.z(), heading.to_degrees());
        writeln!(f, "wants {ahead:.2} ahead and {:.2} to the right {how}, turned {turned:.0}° to the left", at.x())?;
        writeln!(f, "{:8}{:28}{:>7}{:>7}{:>7}{:>7}{:>9}", "", "", "cost", "feet", "hips", "path", "heading")?;
        let mut line = |what: &str, choice: &Choice| {
            let [feet, hips, path, heading] = choice.parts;
            let name = format!("{} {:.2} s", choice.clip, choice.second);
            let cost = choice.cost();
            writeln!(f, "{what:8}{name:28}{cost:7.2}{feet:7.2}{hips:7.2}{path:7.2}{heading:9.2}")
        };
        line("best", &self.best)?;
        self.playing.iter().try_for_each(|choice| line("played", choice))?;
        let group = self.decided().map_or(String::new(), |group| format!(", most of all for the {group}"));
        match self.verdict {
            Verdict::Taken => write!(f, "took the best{group}"),
            Verdict::Playing => write!(f, "went on: it plays the best"),
            Verdict::Feel => write!(f, "went on: the best is cheaper by less than `feel`{group}"),
            Verdict::Second => write!(f, "went on: a step plays for a second unless another gets clearly closer"),
            Verdict::Stopping => write!(f, "went on: it comes to rest already"),
        }
    }
}

impl Motions {
    // Each frame costs what it does as fast as it would be played.
    fn choice(&self, query: &[i16; 32], row: usize, aim: Aim<'_>) -> Choice {
        let frame = &self.frames[row];
        let (seen, price) = (self.seen(row, aim.haste(row)), aim.price(row) as f64);
        let part = |lanes: std::ops::Range<usize>| {
            let squares = lanes.map(|k| (f64::from(query[k]) - seen[k] as f64).powi(2));
            squares.sum::<f64>() / (4096. * 4096.)
        };
        Choice {
            clip: self.clips.get(usize::from(frame.clip)).map_or(String::new(), |clip| clip.name.clone()),
            second: f64::from(frame.index) / HZ,
            parts: [part(0..12), part(12..15), part(15..21) + price / (4096. * 4096.), part(21..27)],
        }
    }

    /// Tell of a search that came to `next`. `kept` is whether the figure went on all the same.
    pub(super) fn explain(
        &self,
        query: &[i16; 32],
        current: Option<usize>,
        aim: Aim<'_>,
        next: usize,
        kept: bool,
    ) -> Why {
        let stop = aim.wish.stops();
        let (mut best, mut verdict) = (next, Verdict::Taken);
        if Some(next) == current {
            verdict = Verdict::Playing;
            if let Some(free) = self.best(query, None, aim).map(|i| i as usize).filter(|&free| free != next) {
                (best, verdict) = (free, Verdict::Feel);
            }
        } else if kept {
            verdict = if stop { Verdict::Stopping } else { Verdict::Second };
        }
        let played = current.map(|i| self.choice(query, i, aim));
        Why { wish: *aim.wish, playing: played, best: self.choice(query, best, aim), verdict }
    }
}

/// The matching state of the whole body, if it is in one, with the frame that says how quickly it plays and that of now.
pub(super) fn playing<'a>(machine: &'a Machine, animator: &Animator) -> Option<(&'a Matched, &'a Motions, [usize; 2])> {
    let playing = animator.current()?;
    let matched = machine.states[machine.find(&playing.state)?].matching.as_ref()?;
    let cut = playing.cuts.last()?;
    let sequence = matched.clips.get(usize::from(cut.clip))?;
    let set = matched.motions.as_deref()?;
    Some((matched, set, [sequence.pace(set, cut.time, playing.time), sequence.row(playing.time)]))
}

/// Which feet stand at this moment of the recording, if the game moves a figure that plays one. Where the recording
/// moves it the feet are in place already.
pub(crate) fn planted(machine: &Machine, animator: &Animator) -> Option<[bool; 2]> {
    let (_, set, [_, row]) = playing(machine, animator).filter(|(matched, ..)| matched.lead == Lead::Game)?;
    Some(set.frames[row].planted)
}

/// Whether a recording moves the figure over the ground.
pub(crate) fn leads(machine: &Machine, animator: &Animator) -> bool {
    playing(machine, animator).is_some_and(|(matched, ..)| matched.lead == Lead::Clip)
}

impl Library {
    /// How fast the last step of a recording that leads this figure went over the ground, in metres per second in
    /// the world, as far as the figure shows it already in a fade. `None` where the game leads. A body has this speed to
    /// stay below its figure.
    pub fn led(&self, world: &World, entity: Entity) -> Option<Vec3> {
        let animator = world.get::<Animator>(entity)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        let size = world.get(entity).map_or(1., Build::stride);
        leads(&machine, animator).then(|| world.global(entity).basis * animator.moved.by((size / Tick::DT) as f32))
    }

    /// Why the next `animate` at this tick, with this wish, chooses what a figure plays. `None` if it is in no
    /// matching state or does not search in this tick, which it does in every sixth and at each new wish. `body` is
    /// whether [`Self::animate_collect`] gets the wish with a body, whose small changes are not new.
    pub fn why(&self, world: &World, entity: Entity, wish: Option<&Wish>, body: bool, tick: u64) -> Option<Why> {
        let mut animator = world.get::<Animator>(entity)?.clone();
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        let size = world.get(entity).map_or(1., Build::stride);
        let mut why = None;
        let time = animator::Passed::new(&animator, Tick::DT, size, entity, tick, wish, body);
        animator.step(&machine, time, Some(&mut why));
        why
    }
}

/// Green where the figure wants to go within a second, yellow where the frame that it plays leads, with its name.
pub(crate) fn overlay(world: &World, library: &Library, wishes: &BTreeMap<Entity, Wish>, out: &mut Overlay) {
    for (entity, animator) in world.all::<Animator>() {
        let Ok(machine) = library.machine(&animator.model, &animator.graph) else { continue };
        let Some((matched, set, [played, row])) = playing(&machine, animator) else { continue };
        let place = world.global(entity);
        let size = world.get(entity).map_or(1., Build::stride) as f32;
        // Above the floor, or it hides them.
        let at = |offset: Vec3| place * Vec3::new(offset.x, 0.03, offset.z);
        let wish = wishes.get(&entity).copied().unwrap_or_else(|| matched.wish(&machine, &animator.parameters));
        let mut from = at(Vec3::ZERO);
        let recorded = wish.of_size(size.into());
        let aim = Aim { wish: &recorded, speeds: matched.speeds.as_ref() };
        let haste = aim.haste(played);
        for (offset, _) in wish.trajectory(set.start(row as u32, aim, haste).by(size)) {
            let to = at(offset);
            out.lines.push((from, to, GOAL));
            from = to;
        }
        let way: Vec<_> = (0..7).map(|k| at(set.leads(row, f64::from(5 * k) * haste).0.by(size))).collect();
        out.lines.extend(way.windows(2).map(|pair| (pair[0], pair[1], BONE)));
        let frame = &set.frames[row];
        let name = &set.clips[usize::from(frame.clip)].name;
        let end = way.last().copied().unwrap_or(from);
        out.labels.push((end, format!("{name} {:.2} s", f64::from(frame.index) / HZ), BONE));
    }
}
