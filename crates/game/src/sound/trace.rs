//! The echo of the shapes around a listener, with nothing marked. Rays start at the ear and bounce. An
//! image of the ear in each wall gives the first reflections, and what comes back later the decay of this
//! space and of one beyond an opening. A pass can stop between any two queries and go on in the next picture.
mod field;
mod live;
mod materials;
#[cfg(all(test, feature = "physics"))]
pub(super) mod tests;
mod walk;

use super::rays::Rays;
use super::space::Around;
use crate::library::Library;
use agentengine_audio::{Bounce, Energy};
use agentengine_core::{Fault, Result, Vec3};
pub(super) use live::{Info, RAYS, Scene, Target};
use materials::Materials;
use std::cell::Cell;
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
    pub(crate) seconds: f32,
}

/// One whole pass at once, for whoever asks without a loudspeaker. A bake has a hundred times the directions.
pub(crate) fn survey(around: &Around, library: &Library, at: Vec3, bake: bool) -> Result<Survey> {
    if !at.is_finite() {
        return Err(Fault::new("the listening point is not finite").fix("give three finite coordinates in the scene"));
    }
    let spent = Cell::new(0);
    let ask = Rays::limited(around, &spent, u32::MAX);
    if !ask.physics {
        return Err(Fault::new("there is no physics to measure")
            .fix("add Physics and step it with the scene's solid walls before measuring"));
    }
    let mut round = Round::new(at, if bake { FIRST * 100 } else { FIRST }, true);
    round.advance(&ask, &Materials::read(library)?);
    if round.inside {
        return Err(Fault::new("the listening point is in a solid").fix("move the point away from the wall"));
    }
    Ok(round.finish())
}
