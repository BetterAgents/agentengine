//! What answers in a room, prepared before it reaches the audio callback.
use crate::{Frame, Reverb, convolve, reverb};
use agentengine_core::{Fault, Result, Vec3};

/// What a slot of [`Controller::room`](crate::Controller::room) plays.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// Early taps and a network of delays.
    Network(Reverb),
    /// An impulse response.
    Response(Response),
}

impl Place {
    pub(crate) fn check(&self) -> Result<()> {
        match self {
            Self::Network(reverb) => reverb.check(),
            Self::Response(_) => Ok(()),
        }
    }
}

/// The mixer owns each unit in one box, returned to the controller for destruction.
#[allow(clippy::large_enum_variant, reason = "the unit is already boxed")]
pub(crate) enum Unit {
    Network(reverb::Unit),
    Response(convolve::Convolver),
}

impl Unit {
    pub fn new(room: &Place, rate: u32) -> Self {
        match room {
            Place::Network(reverb) => Self::Network(reverb::Unit::new(reverb, rate)),
            Place::Response(response) => Self::Response(convolve::Convolver::new(response, rate)),
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut [Frame]) {
        match self {
            Self::Network(unit) => unit.process(input, out),
            Self::Response(unit) => unit.process(input, out),
        }
    }
}

/// Band centres in Hz, low to high.
pub const BANDS: [f32; 4] = [125., 500., 2000., 8000.];

/// How loudly a place answers over time. Zero is silence, otherwise -96 dB plus 0.376 dB per step.
#[derive(Clone, Debug, PartialEq)]
pub struct Energy {
    /// Band, 10 ms step, then direction in the world (+X, +Z, -X, -Z).
    pub early: [[[u8; 4]; 20]; 4],
    /// Band, then steps from 0.2 to 10 s, each 4.35% longer than the preceding one.
    pub late: [[u8; 92]; 4],
    /// Direction of the tail. A length of 127 puts all of it there.
    pub from: [i8; 3],
}

/// One early reflection. A response takes at most 24.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounce {
    /// Seconds after the direct sound.
    pub delay: f32,
    /// Linear gain in each of the four [`BANDS`].
    pub gain: [f32; 4],
    /// Direction from the listener.
    pub from: Vec3,
}

/// A stereo response prepared outside the callback.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    _private: (),
}

impl Response {
    /// Prepare a response from an energy table and early reflections.
    pub fn from_energy(_energy: &Energy, _early: &[Bounce], _rate: u32, _seconds: f32) -> Result<Self> {
        Err(unavailable())
    }

    /// Prepare a response from a stereo impulse recording at the given rate in Hz.
    pub fn from_samples(_stereo: &[Frame], _rate: u32) -> Result<Self> {
        Err(unavailable())
    }
}

fn unavailable() -> Fault {
    Fault::new("echo by convolution is not built yet").fix("use Place::Network with a Reverb")
}
