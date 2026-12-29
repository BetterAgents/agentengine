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
use field::{Field, encode};
#[cfg(test)]
pub(super) use live::MOST;
pub(super) use live::{Info, Scene, Target, allowance};
use materials::Materials;
use std::cell::Cell;
use walk::Round;

/// So many directions has a pass, and so many passes in a row have directions of their own.
const FIRST: u32 = 64;
const PARTS: usize = 4;
pub(super) const SPEED: f32 = 343.;
pub(super) const FAR: f32 = 120.;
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
    pub(crate) seconds: f32,
    pub(crate) rays: u32,
}

/// What is wrong with the surfaces of a mod.
#[cfg(feature = "mods")]
pub(crate) fn check_layers(library: &Library) -> Option<Fault> {
    let file = library.mods()?.file_of("acoustics/absorption.toml")?;
    Materials::read(library).err().map(|fault| Fault { file, ..fault })
}

/// One whole pass at once, for whoever asks without a loudspeaker. A bake has 25 times as many directions, a hundred
/// times those of one pass of the live echo.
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
    let count = FIRST * if bake { 100 } else { PARTS as u32 };
    let mut round = Round::new(at, count, (0, 1), true);
    round.advance(&ask, &Materials::read(library)?);
    Ok(Survey::of(&round, [&round].into_iter()))
}

impl Survey {
    /// All passes count the same. What depends on the very place of the ear is only from those at that of the last one.
    fn of<'a>(last: &Round, passes: impl Iterator<Item = &'a Round> + Clone) -> Self {
        let n = passes.clone().count();
        let mut fields: [Field; 2] = Default::default();
        for pass in passes.clone() {
            for (sum, new) in fields.iter_mut().zip(&pass.fields) {
                sum.add(new, n);
            }
        }
        let here = passes.clone().filter(|pass| pass.ear == last.ear);
        let mut early: Vec<_> = here.flat_map(|pass| &pass.early).cloned().collect();
        early.sort_by(|a, b| a.delay.total_cmp(&b.delay));
        early.dedup_by(|a, b| (a.delay - b.delay).abs() < 1e-5 && a.from.distance_to(b.from) < 0.02);
        early.truncate(TAPS);
        let (energy, decay, seconds) = encode(&fields);
        let landed: u32 = passes.clone().map(|pass| pass.landed).sum();
        let count: u32 = passes.clone().map(|pass| pass.count).sum();
        Self {
            energy,
            early,
            size: std::array::from_fn(|i| last.spans[2 * i] + last.spans[2 * i + 1]),
            decay,
            open: 1. - landed as f32 / count as f32,
            seconds,
            rays: passes.map(|pass| pass.rays).sum(),
        }
    }
}
