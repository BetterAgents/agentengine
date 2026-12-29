//! The host's listeners and the voice end of one connection. No traffic in this build.
use super::Pipe;

/// Shared by the host's connections.
#[derive(Default)]
pub struct Switch;

impl Switch {
    /// Speakers that this listener may hear, one bit per speaker.
    pub fn allow(&self, _listener: u8, _speakers: u8) {}
}

/// Nonblocking datagrams for a voice worker.
pub struct VoiceEnd;

impl Pipe {
    pub fn voice(&self) -> VoiceEnd {
        VoiceEnd
    }
}

impl VoiceEnd {
    /// False when the datagram was dropped.
    pub fn send(&self, _packet: &[u8]) -> bool {
        false
    }
    pub fn next(&self) -> Option<Vec<u8>> {
        None
    }
    /// Fraction of datagrams lost.
    pub fn loss(&self) -> f32 {
        0.
    }
}
