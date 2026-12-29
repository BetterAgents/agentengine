/// A mono copy of the output for removing loudspeaker echo from a microphone.
pub struct Tap {
    pub(crate) rate: u32,
}

impl Tap {
    /// Copy up to `mono.len()` frames and return how many were available.
    pub fn read(&mut self, _mono: &mut [f32]) -> usize {
        0
    }

    /// Sample rate of the output, in Hz.
    pub fn rate(&self) -> u32 {
        self.rate
    }
}
