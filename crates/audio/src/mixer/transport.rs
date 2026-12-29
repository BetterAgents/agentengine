//! Arrival times belong to the output clock. Pitch advances the source clock.
use super::{Cursor, Moment, Voice};

/// Remaining time in seconds. Round to device frames before subtracting a block,
/// so arriving on a sample stays exact even through a change of device.
#[derive(Clone, Copy, Default)]
pub(super) struct Delay(pub f64);

impl Delay {
    fn frames(self, rate: u32) -> usize {
        (self.0 * f64::from(rate)).round() as usize
    }

    pub fn take(&mut self, frames: usize, rate: u32) -> usize {
        if self.0 == 0. {
            return 0;
        }
        let left = self.frames(rate);
        self.0 = left.saturating_sub(frames) as f64 / f64::from(rate);
        left.min(frames)
    }
}

#[derive(Clone, Copy)]
pub(super) enum When {
    At(Moment),
    After(Delay),
}

/// Interpolate the multiplier independently of the player's own pitch and
/// the ratio of the two sample rates. Never restart a line at a block boundary.
#[derive(Clone, Copy)]
pub(super) struct Pitch {
    value: f64,
    change: f64,
    target: f32,
    pub left: usize,
}

impl Pitch {
    pub fn new(value: f32) -> Self {
        Self { value: f64::from(value), change: 0., target: value, left: 0 }
    }

    pub fn to(&mut self, target: f32) {
        if self.target != target {
            self.target = target;
            self.left = 1024;
            self.change = (f64::from(target) - self.value) / self.left as f64;
        }
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        let value = self.value as f32;
        if self.left != 0 {
            self.value += self.change;
            self.left -= 1;
            if self.left == 0 {
                self.value = f64::from(self.target);
            }
        }
        value
    }

    pub fn current(self) -> f32 {
        self.value as f32
    }
}

impl Voice {
    /// Read once, before scheduling anything that depends on this block's pitch.
    pub(super) fn listen(&mut self) {
        if let Some(air) = self.handle.air.changed(&mut self.version) {
            self.air = air;
            if self.first {
                self.pitch = Pitch::new(air.pitch);
            } else {
                self.pitch.to(air.pitch);
            }
        }
        self.begin_live(self.paused && self.gain.left == 0);
    }

    pub(super) fn begin_live(&mut self, paused: bool) {
        if self.source.begin_live(paused) {
            self.cursor.clear_history();
            self.shelf.reset_history([0.; 2]);
            self.muffle.reset_history([0.; 2]);
        }
    }

    fn fastest(&self, rate: u32) -> u64 {
        let multiplier = self.pitch.current().max(self.pitch.target);
        Cursor::step(self.source.rate, self.player.pitch * multiplier, rate)
    }

    pub(super) fn prefetch(&mut self, n: usize, rate: u32) {
        if !self.source.streamed() || self.paused && self.gain.left == 0 {
            return;
        }
        let start = self.begin.saturating_add(self.delay.frames(rate));
        if self.first && (self.stopping || self.end.is_some_and(|(.., end)| end <= start)) {
            return;
        }
        let n = n.saturating_sub(start);
        let needed = self.cursor.needed(n, self.fastest(rate));
        if needed > 0 {
            self.source.prefetch(needed);
        }
    }

    /// The fastest step rules out distant moments. Near the mark, integrate
    /// the same steps the cursor will take, including a slowing or redirected glide.
    pub(super) fn until(&self, at: Moment, n: usize, rate: u32) -> usize {
        if self.paused && !self.stopping {
            return n;
        }
        let mut elapsed = self.delay.frames(rate);
        let mut left = self.cursor.remaining(&self.source, at.seconds);
        let mut pitch = self.pitch;
        if self.source.is_live() {
            // Live steps also carry their fractional remainder. Work on a
            // copy of that clock so a moment on an exact ratio lands on time.
            let mut cursor = self.cursor.clone();
            while left != 0 && elapsed < n {
                left = left.saturating_sub(cursor.live_step(self.source.rate, self.player.pitch * pitch.next(), rate));
                elapsed += 1;
            }
            return elapsed;
        }
        if left > n.saturating_sub(elapsed) as u64 * self.fastest(rate) {
            return n;
        }
        while left != 0 && pitch.left != 0 && elapsed < n {
            left = left.saturating_sub(Cursor::step(self.source.rate, self.player.pitch * pitch.next(), rate));
            elapsed += 1;
        }
        let step = Cursor::step(self.source.rate, self.player.pitch * pitch.current(), rate);
        elapsed + left.div_ceil(step) as usize
    }
}

#[cfg(test)]
mod tests {
    use crate::{Air, Mixer, Player, live};

    #[test]
    fn a_speaker_replaced_after_scheduling_waits_for_a_fresh_block() {
        for (device, remaining) in [(48000, 0), (48000, 37), (16000, 37)] {
            let (mut c, mut mixer) = Mixer::new(device);
            let (mut input, source) = live(48000, 0.05);
            let player = Player { air: Air::behind(0.5), ..Player::default() };
            c.play(player, source).unwrap();
            let mut block = [[0.; 2]; 512];
            let used = 1 + 511 * (48000 / device) as usize;
            input.push(&[0.5; 1600][..used + remaining]);
            mixer.mix(&mut block);
            assert!(block[511][0] > 0.);
            assert_eq!(input.waiting(), remaining);

            mixer.schedule(block.len());
            input.clear();
            assert_eq!(input.push(&[0.; 512]), 512);
            mixer.render(&mut block);
            assert_eq!(input.waiting(), 512);
            mixer.mix(&mut block);
            assert_eq!(input.waiting(), 0);
            assert!(block.iter().all(|frame| *frame == [0.; 2]));
        }
    }
}
