//! What a figure is asked for and its recordings do not have.
use super::why::playing;
use super::{Motions, Wish};
use crate::{Animator, Build, Library, space};
use agentengine_core::{Fault, Vec3};
use agentengine_world::{Entity, World};

const WAYS: [(&str, Vec3); 4] =
    [("forward", Vec3::FORWARD), ("back", Vec3::BACK), ("left", Vec3::LEFT), ("right", Vec3::RIGHT)];
/// Steps that play so much quicker than recorded look hurried.
const HURRIED: f64 = 1.4;

/// A direction and whether the wish is too slow for it or too fast, with what to say about it.
#[derive(Clone, Debug)]
pub struct Lack {
    pub way: &'static str,
    pub slow: bool,
    pub fault: Fault,
}

impl Motions {
    /// What a recording keeps up for a second in each of the `WAYS`, in metres per second.
    pub(super) fn fastest(&self) -> [f64; 4] {
        let mut most = [0f64; 4];
        for i in (0..self.frames.len()).filter(|&i| !self.frames[i].last) {
            let at = [0., 10., 20., 30.].map(|rows| self.leads(i, rows).0);
            for (most, (_, way)) in most.iter_mut().zip(WAYS) {
                let thirds = at.windows(2).map(|pair| 3. * (pair[1] - pair[0]).dot(way));
                *most = most.max(thirds.fold(f64::INFINITY, f64::min));
            }
        }
        most
    }
}

impl Library {
    /// What this figure is asked for at this moment and its recordings do not have, if it goes by some. Nothing is wrong
    /// yet where it passes such a speed as it starts or stops. Without a wish the parameters of its graph say it.
    pub fn lacks(&self, world: &World, entity: Entity, wish: Option<&Wish>) -> Option<Lack> {
        let animator = world.get::<Animator>(entity)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        let (matched, set, [_, row]) = playing(&machine, animator)?;
        let size = world.get(entity).map_or(1., Build::stride);
        let speed = wish.copied().unwrap_or_else(|| matched.wish(&machine, &animator.parameters)).of_size(size).speed;
        let most = |a: &usize, b: &usize| speed.dot(WAYS[*a].1).total_cmp(&speed.dot(WAYS[*b].1));
        let k = (0..4).max_by(most)?;
        let (way, asked) = (WAYS[k].0, speed.dot(WAYS[k].1));
        let fastest = matched.fastest[k];
        // To know the slowest takes a look at every row, so first see whether it stands.
        let stands = (0.05..HURRIED * fastest.max(0.05)).contains(&asked) && set.pauses(row);
        let slowest = stands.then(|| matched.slowest.get_or_init(|| set.slowest(matched.speeds.as_ref()))[k]);
        let slow = slowest.is_some_and(|least| least.is_none_or(|least| asked < least.into()));
        if !slow && asked <= HURRIED * fastest.max(0.05) {
            return None;
        }
        let name = &self.graph(&animator.graph)?.states.get(&animator.current()?.state)?.r#match;
        // As the game says it, which knows nothing of the size of the figure.
        let size = size * f64::from(space::length(world.global(entity).basis * WAYS[k].1));
        let shown = |speed: f64, places: usize| format!("{:.places$} m/s", speed * size);
        let (have, steps) = match slowest.filter(|_| slow) {
            Some(Some(least)) => (format!("set off from {} on", shown(least.into(), 2)), "slower steps"),
            Some(None) => ("never set off that way".to_owned(), "a start that way"),
            None if fastest < 0.05 => ("never go that way".to_owned(), "steps that way"),
            None => (format!("go up to {}", shown(fastest, 1)), "faster steps"),
        };
        let asked = shown(asked, if slow { 2 } else { 1 });
        let cause = format!("it is asked to go {asked} {way}, and the recordings of `{name}` {have}");
        let clip = format!("a state of `{}` with a clip for this speed", animator.graph);
        let fix = format!("record {steps} for motions/{name}.toml, play {clip}, or ask for another speed");
        Some(Lack { way, slow, fault: Fault::new(cause).fix(fix) })
    }
}
