//! Arrival times belong to the output clock. Pitch advances the source clock.
use super::{Cursor, Moment, Request, Voice};
use crate::source::ONE;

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
    pub(super) fn listen(&mut self, request: Request, rate: u32) {
        if let Some((air, falloff)) = self.handle.air.changed(&mut self.version) {
            self.air = air;
            self.falloff = falloff;
            if self.first {
                self.pitch = Pitch::new(air.pitch);
            } else {
                self.pitch.to(air.pitch);
            }
        }
        self.begin_live(self.paused && self.gain.left == 0, Some((request, rate)));
    }

    pub(super) fn begin_live(&mut self, paused: bool, request: Option<(Request, u32)>) {
        if self.source.begin_live(paused, request) {
            self.cursor.clear_history();
            self.shelf.reset_history([0.; 2]);
            self.muffle.reset_history([0.; 2]);
        }
    }

    fn fastest(&self, rate: u32) -> u64 {
        let multiplier = self.pitch.current().max(self.pitch.target);
        Cursor::step(self.source.rate, self.player.pitch * multiplier, rate)
    }

    /// How much would be lost without it: least for a voice that stops, most for one without an end.
    /// Then the device frames until it is over, also those before it begins.
    pub(super) fn left(&self, rate: u32) -> (bool, bool, u64) {
        let step = Cursor::step(self.source.rate, self.player.pitch * self.pitch.target, rate);
        // Nobody knows how long it waits for a moment.
        let wait = if self.player.at.is_some() { u64::MAX } else { self.delay.frames(rate) as u64 };
        let end = self.cursor.left(&self.source).map(|left| wait.saturating_add(left * ONE / step));
        let stop = match self.end {
            _ if self.stopping => Some(self.gain.left as u64),
            Some((When::After(delay), fade, _)) => Some((delay.frames(rate) + (fade * rate as f32) as usize) as u64),
            _ => None,
        };
        let left = end.into_iter().chain(stop).min();
        (!self.stopping, left.is_none(), left.unwrap_or(0))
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
    use crate::{Air, Clip, Mixer, Player, allocation::no_heap, live};

    #[test]
    fn only_arrival_fades_keep_their_seconds_across_two_device_changes() {
        for delay in [None, Some(0), Some(173)] {
            let (mut c, mut mixer) = Mixer::new(48000);
            let clip = Clip::generated(48000, vec![[0.5; 2]; 64000]).unwrap();
            let air = Air { rooms: [1.; 2], ..Air::default() };
            let play = c.play(Player { air, ..Player::default() }, clip).unwrap();
            mixer.mix(&mut [[0.; 2]; 700]);
            if let Some(frames) = delay {
                c.stop_after(0, frames as f32 / 48000., 1.).unwrap();
            } else {
                c.stop_at(&[0], None, 1.).unwrap();
            }
            let mut out = vec![[0.; 2]; 24173];
            let mut render = |rate, n| {
                mixer.rate = rate;
                for part in out[..n].chunks_mut(431) {
                    no_heap(|| mixer.mix(part));
                    // Both sends follow the same fade as the direct signal.
                    for room in mixer.rooms.iter() {
                        assert!(part.iter().zip(&room.input).all(|(frame, &send)| frame[0] == send));
                    }
                }
                out[n - 1][0]
            };
            // Half a second, then two quarters. A legacy stop_at keeps
            // counting frames at the original rate throughout.
            let (second, last) = if delay.is_some() { (24000, 6000) } else { (12000, 12000) };
            assert!((render(48000, 24000 + delay.unwrap_or(0)) - 0.25).abs() < 0.001);
            assert!((render(96000, second) - 0.125).abs() < 0.001);
            assert!(render(24000, last - 1).abs() < 0.001);
            assert!(play.playing());
            render(24000, 1);
            assert!(!play.playing());
            assert_eq!(render(24000, 1), 0.);
        }
    }

    #[test]
    fn an_offline_rate_change_does_not_restart_the_minimum_fade() {
        let (mut c, mut mixer) = Mixer::new(48000);
        let clip = Clip::generated(48000, vec![[0.5; 2]; 4096]).unwrap();
        let play = c.play(Player::default(), clip).unwrap();
        mixer.offline(&mut [[0.; 2]; 200]);
        c.stop_after(0, 0., 1. / 32.).unwrap();
        mixer.offline(&mut [[0.; 2]; 1500 - 128]);
        mixer.rate = 24000;
        mixer.offline(&mut [[0.; 2]; 63]);
        // One frame at 24 kHz is four at 96 kHz, even so close to silence.
        mixer.rate = 96000;
        mixer.offline(&mut [[0.; 2]; 3]);
        assert!(play.playing());
        mixer.offline(&mut [[0.; 2]; 1]);
        assert!(!play.playing());
    }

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

            mixer.schedule(block.len(), Default::default());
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
