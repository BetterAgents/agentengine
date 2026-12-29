//! A listener and its image in each wall. The next few reflections sample the
//! diffuse field, giving a decay for this room and one for a space beyond it.
//! A pass can stop between *any* two queries, including a hit and its return.
mod field;
mod live;
mod materials;
#[cfg(all(test, feature = "physics"))]
pub(super) mod tests;
mod walk;

use super::rays::Rays;
use agentengine_audio::{Bounce, Energy};
use agentengine_core::Vec3;
pub(super) use live::{Info, Scene, Target};
use materials::Materials;
use std::rc::Rc;
use walk::Round;

const FIRST: u32 = 64;
const SPEED: f32 = 343.;
const FAR: f32 = 120.;
const TAPS: usize = 24;
// Approximate indoor air attenuation in dB per metre, in order of BANDS.
const AIR: [f32; 4] = [0.0004, 0.001, 0.004, 0.025];

/// Size in metres along the scene axes and decay times in seconds, in order of BANDS.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Survey {
    pub(crate) energy: Energy,
    pub(crate) early: Vec<Bounce>,
    pub(crate) size: [f32; 3],
    pub(crate) decay: [f32; 4],
    pub(crate) open: f32,
    pub(crate) rays: u32,
    pub(crate) first_rays: u32,
    pub(crate) seconds: f32,
}

#[derive(Default)]
struct Stats {
    size: [f32; 3],
    decay: [f32; 4],
    open: f32,
    rays: u32,
    first_rays: u32,
    seconds: f32,
    inside: bool,
}

/// A single, resumable measurement. Moving the listener discards only unfinished paths.
#[derive(Default)]
pub struct Tracer {
    round: Option<Box<Round>>,
    surfaces: Rc<Materials>,
    stats: Stats,
    bake: bool,
    sequence: u32,
    average: Option<Box<[field::Field; 2]>>,
}

impl Tracer {
    /// Spend no more than the supplied share of the separate echo allowance.
    pub fn work(&mut self, ask: &Rays, ear: Vec3, budget: u32) -> Option<(Energy, Vec<Bounce>)> {
        let ask = ask.share(budget);
        if !ear.is_finite() || ask.remaining() == 0 {
            return None;
        }
        let count = if self.bake { FIRST * 100 } else { FIRST };
        if self.round.as_ref().is_none_or(|round| round.ear != ear) {
            self.round = Some(Box::new(Round::new(ear, count, self.sequence)));
        }
        let round = self.round.as_mut()?;
        let before = ask.spent.get();
        let done = round.advance(&ask, &self.surfaces);
        round.rays += ask.spent.get() - before;
        if !done {
            return None;
        }
        let round = self.round.take()?;
        let result = round.finish(&mut self.stats, &mut self.average, self.sequence);
        self.sequence += 1;
        Some(result)
    }

    fn measure(&mut self, ask: &Rays, at: Vec3) -> Option<Survey> {
        let (energy, early) = self.work(ask, at, ask.remaining())?;
        let Stats { size, decay, open, rays, first_rays, seconds, .. } = self.stats;
        Some(Survey { energy, early, size, decay, open, rays, first_rays, seconds })
    }
}

// The authoring command supplies the initialized session's Around, even when
// hearing.ear points somewhere else. A bake increases the directions, not the
// time step or the number of samples per audio frame.
#[cfg(all(test, feature = "physics"))]
pub(crate) fn survey(
    around: &super::Around<'_>,
    library: &crate::library::Library,
    at: Vec3,
    bake: bool,
) -> agentengine_core::Result<Survey> {
    use agentengine_core::Fault;
    if !at.is_finite() {
        return Err(Fault::new("the listening point is not finite").fix("give three finite coordinates in the scene"));
    }
    let spent = std::cell::Cell::new(0);
    let ask = Rays::limited(around, &spent, u32::MAX);
    if !ask.physics || ask.flat {
        return Err(Fault::new("there is no physics in space to measure")
            .fix("add Physics and step it with the scene's solid walls before measuring"));
    }
    let mut tracer = Tracer { surfaces: Rc::new(Materials::read(library)?), bake, ..Tracer::default() };
    let answer = tracer.measure(&ask, at).ok_or_else(|| {
        Fault::new("the room measurement could not finish").fix("choose a listening point inside the scene")
    })?;
    if tracer.stats.inside {
        return Err(Fault::new("the listening point is in a solid").fix("move the point away from the wall"));
    }
    Ok(answer)
}
