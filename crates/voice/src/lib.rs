#![doc = include_str!("../README.md")]

mod listen;
mod talk;

mod clean;
mod mic;

use agentengine_audio::Tap;
use agentengine_core::{Fault, Result};
pub use listen::Listener;
pub use mic::{Cpal, File, Tone};
use std::sync::Arc;
pub use talk::Talker;

/// Samples per second, mono, on both sides of the codec.
pub const RATE: u32 = 48_000;
/// One packet carries 20 ms of speech.
pub const FRAME: usize = 960;

/// Speech between a sender and the listeners chosen by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    /// Peer number assigned by the host.
    pub speaker: u8,
    /// Loudness from 0 to 15.
    pub level: u8,
    /// End of this stretch of speech.
    pub last: bool,
    /// Counts frames through silence, wrapping at 65536.
    pub number: u16,
    /// Opus, at most 250 bytes.
    pub data: Vec<u8>,
}

/// Input from a device or a sample source.
pub trait Mic: Send {
    /// Return the number of samples supplied at [`RATE`], without waiting for more.
    fn read(&mut self, mono: &mut [f32]) -> Result<usize>;

    /// Local name for the input meter. This must not start capture.
    fn device(&self) -> &str {
        "microphone"
    }

    /// Stop live capture and discard queued samples before the next press.
    fn close(&mut self) {}
}

/// The game's transport. Both directions are nonblocking.
pub trait Line: Send + Sync {
    /// False if the packet had to be dropped.
    fn send(&self, packet: &Packet) -> bool;
    /// Take one incoming packet if available.
    fn next(&self) -> Option<Packet>;
    /// Estimated fraction of packets lost.
    fn loss(&self) -> f32;
}

/// Destination for decoded mono samples, one stream per speaker.
pub trait Ear: Send {
    /// Append samples at [`RATE`].
    fn push(&mut self, speaker: u8, mono: &[f32]);
    /// Samples queued for this speaker.
    fn waiting(&self, speaker: u8) -> usize;
}

/// Options for the voice worker.
#[derive(Clone, Copy, Debug, Default)]
pub struct How {
    /// Detect speech automatically instead of requiring a held key.
    pub open: bool,
}

/// What the worker can report without exposing recorded samples.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// Microphone level, from silence to 1.
    pub level: f32,
}

/// Controls for the worker that runs the microphone and playback every 10 ms.
pub struct Voice;

impl Voice {
    /// Start listening, optionally also sending speech. No device is opened in this build.
    pub fn start(
        _mic: Option<Box<dyn Mic>>,
        _line: Arc<dyn Line>,
        _ear: Box<dyn Ear>,
        _tap: Option<Tap>,
        _how: How,
    ) -> Result<Self> {
        Err(Fault::new("voice is not built yet").fix("leave voice off in this build"))
    }

    /// Whether the talk key is held.
    pub fn talk(&self, _on: bool) {}

    /// Set one speaker's volume. Zero mutes the speaker.
    pub fn set(&self, _speaker: u8, _volume: f32) {}

    /// Read the latest report.
    pub fn state(&self) -> State {
        State::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silent;
    impl Line for Silent {
        fn send(&self, _: &Packet) -> bool {
            false
        }
        fn next(&self) -> Option<Packet> {
            None
        }
        fn loss(&self) -> f32 {
            0.
        }
    }
    impl Ear for Silent {
        fn push(&mut self, _: u8, _: &[f32]) {}
        fn waiting(&self, _: u8) -> usize {
            0
        }
    }

    #[test]
    fn starting_needs_no_device() {
        assert_eq!(FRAME * 50, RATE as usize);
        let voice = Voice::start(None, Arc::new(Silent), Box::new(Silent), None, How::default());
        assert!(voice.is_err_and(|fault| fault.cause.contains("not built yet") && !fault.fix.is_empty()));
    }
}
