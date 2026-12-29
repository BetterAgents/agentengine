//! A prepared response running on the mixer.
use crate::{Frame, Response};

pub(crate) struct Convolver;

impl Convolver {
    pub fn new(_response: &Response, _rate: u32) -> Self {
        Self
    }

    pub fn process(&mut self, _input: &[f32], out: &mut [Frame]) {
        out.fill([0.; 2]);
    }
}
