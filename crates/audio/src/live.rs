//! Mono samples supplied while a sound plays.
use crate::{Clip, Source};

/// The writing end of a [`live`] sound.
pub struct LiveIn;

/// Make a live sound at `rate` Hz with space for `seconds` of samples. Silent in this build.
pub fn live(rate: u32, _seconds: f32) -> (LiveIn, Source) {
    let silent = Clip::generated(rate.clamp(1, 768_000), [[0.; 2]]).expect("one silent frame at a valid rate");
    (LiveIn, silent.into())
}

impl LiveIn {
    /// Offer mono samples and return how many were accepted.
    pub fn push(&mut self, _mono: &[f32]) -> usize {
        0
    }

    /// Samples that have yet to play.
    pub fn waiting(&self) -> usize {
        0
    }
}
