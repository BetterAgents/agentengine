//! Time scale speech by joining matching waves at their original sample rate.
use crate::{FRAME, RATE};

const OVERLAP: usize = RATE as usize / 200; // 5 ms
const LONGEST: usize = 3 * OVERLAP;
const LIMIT: i64 = (FRAME * 15 / 100) as i64;

pub(super) struct Timing {
    pub delay: i64,
    pub target: i64,
    pub reserve: i64,
    pub uncertainty: i64,
}

pub(super) struct Stretch {
    audio: [f32; 2 * FRAME],
    // Unplayed end of the preceding packet. A 10 ms pitch period can be
    // repeated once, then paid out over several 3 ms adjustments.
    pending: usize,
    adjusting: i64,
    started: bool,
}

impl Default for Stretch {
    fn default() -> Self {
        Self { audio: [0.; 2 * FRAME], pending: 0, adjusting: 0, started: false }
    }
}

impl Stretch {
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Release part of the unplayed tail without changing the wave history.
    pub fn take(&mut self, count: usize) -> Option<&[f32]> {
        let start = self.audio.len() - self.pending;
        self.pending = self.pending.checked_sub(count)?;
        Some(&self.audio[start..start + count])
    }

    /// Correct toward the target without hunting. Concealment has no timing
    /// request, so five missing packets still give exactly 100 ms of filling.
    pub fn process(
        &mut self,
        input: &[f32; FRAME],
        timing: Option<Timing>,
        last: bool,
        out: &mut [f32; 2 * FRAME],
    ) -> usize {
        self.audio.copy_within(FRAME.., 0);
        self.audio[FRAME..].copy_from_slice(input);
        let mut longest = LONGEST;
        if let Some(Timing { delay, target, reserve, uncertainty }) = timing {
            let error = target - delay;
            // Repeating a wave commits its full length, even though only
            // part of it reaches the sink in this step. Count the tail too.
            let room = error + FRAME as i64 - self.pending as i64 - uncertainty;
            longest = room.clamp(OVERLAP as i64, LONGEST as i64) as usize;
            // A fast device can exhaust the minimum reserve before the
            // difference reaches a packet. Leave a step each for arrival
            // quantization and writing to the ear.
            if delay < reserve.max(FRAME as i64) {
                self.adjusting = 1;
            } else if error.abs() > FRAME as i64 {
                self.adjusting = error.signum();
            } else if error * self.adjusting <= OVERLAP as i64 {
                self.adjusting = 0;
            }
            // We can still release a saved tail, but starting another
            // pitch period needs at least one whole overlap of headroom.
            if self.adjusting > 0 && self.pending < LIMIT as usize && room < OVERLAP as i64 {
                self.adjusting = 0;
            }
        } else {
            self.adjusting = 0;
        }
        let len = if last {
            FRAME + self.pending // drain the tail before silence
        } else if self.started {
            (FRAME as i64 + self.adjusting * LIMIT) as usize
        } else {
            FRAME
        };

        let old = FRAME - self.pending;
        let start = if old + len > self.audio.len() {
            old - self.period(old, true, longest)
        } else if old + len + LONGEST < self.audio.len() {
            old + self.period(old, false, LONGEST)
        } else {
            old
        };
        out[..len].copy_from_slice(&self.audio[start..start + len]);
        if old != start {
            for (i, sample) in out[..OVERLAP].iter_mut().enumerate() {
                let mix = (i + 1) as f32 / OVERLAP as f32;
                *sample = self.audio[old + i] * (1. - mix) + *sample * mix;
            }
        }
        self.pending = self.audio.len() - start - len;
        self.started = !last;
        len
    }

    // Compare five milliseconds at every lag from 5 to 15 ms. Normalizing by
    // both energies penalizes a mismatch in loudness as well as in phase.
    fn period(&self, old: usize, repeat: bool, longest: usize) -> usize {
        let wave = &self.audio[old..old + OVERLAP];
        let energy = wave.iter().map(|v| v * v).sum::<f32>();
        let mut best = (f32::NEG_INFINITY, OVERLAP);
        for lag in OVERLAP..=longest {
            let at = if repeat { old - lag } else { old + lag };
            let mut product = 0.;
            let mut sum = energy;
            for (&a, &b) in wave.iter().zip(&self.audio[at..at + OVERLAP]) {
                product += a * b;
                sum += b * b;
            }
            let score = product / (sum + 1e-12);
            if score > best.0 {
                best = (score, lag);
            }
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_a_partial_wave_early_preserves_every_sample_and_the_delay_budget() {
        let play = |early| {
            let mut stretch = Stretch::default();
            let mut out = [0.; FRAME * 2];
            let mut audio = Vec::new();
            let input = std::array::from_fn(|i| (std::f32::consts::TAU * i as f32 / 560.).sin());
            let delay = 1503;
            for _ in 0..2 {
                let timing = Timing { delay, target: FRAME as i64, reserve: 1504, uncertainty: 0 };
                let n = stretch.process(&input, Some(timing), false, &mut out);
                audio.extend_from_slice(&out[..n]);
            }
            let tail = stretch.pending();
            assert!(tail > 0);
            assert!(delay as usize + audio.len() - 2 * FRAME + tail <= 2 * FRAME);
            if early {
                assert!(stretch.take(tail + 1).is_none());
                audio.extend_from_slice(stretch.take(tail / 2).unwrap());
            }
            let n = stretch.process(&input, None, true, &mut out);
            audio.extend_from_slice(&out[..n]);
            assert_eq!(stretch.pending(), 0);
            audio
        };
        assert_eq!(play(true), play(false));
    }

    #[test]
    fn growth_waits_for_room_for_a_whole_overlap_at_the_latest_callback_phase() {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        let mut render = |uncertainty| {
            let timing = Timing { delay: 1250, target: FRAME as i64, reserve: 1504, uncertainty };
            stretch.process(&[0.25; FRAME], Some(timing), false, &mut out)
        };
        assert_eq!(render(479), FRAME);
        assert_eq!(render(479), FRAME);
        assert_eq!(render(0), FRAME + LIMIT as usize);
    }

    #[test]
    fn no_correction_inside_one_packet_and_silence_is_finite() {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        for error in [0, FRAME as i64, -(FRAME as i64)] {
            let input = std::array::from_fn(|i| i as f32 / FRAME as f32);
            let timing = Timing { delay: 2000, target: 2000 + error, reserve: 0, uncertainty: 0 };
            assert_eq!(stretch.process(&input, Some(timing), false, &mut out), FRAME);
            assert_eq!(out[..FRAME], input);
        }
        for _ in 0..12 {
            let timing = Timing { delay: 2000, target: 5000, reserve: 0, uncertainty: 0 };
            stretch.process(&[0.; FRAME], Some(timing), false, &mut out);
        }
        assert!(out.iter().all(|&v| v == 0.));
    }

    #[test]
    fn changing_length_by_fifteen_percent_keeps_pitch_and_a_continuous_wave() {
        for frequency in [125., 200., 320., 440.] {
            for direction in [-1, 1] {
                let mut stretch = Stretch::default();
                let mut audio = Vec::new();
                let mut out = [0.; 2 * FRAME];
                for n in 0..100 {
                    let input = std::array::from_fn(|i| {
                        let t = (n * FRAME + i) as f32 / RATE as f32;
                        0.5 * (std::f32::consts::TAU * frequency * t).sin()
                    });
                    let timing = Timing { delay: 4000, target: 4000 + direction * 3000, reserve: 0, uncertainty: 0 };
                    let size = stretch.process(&input, Some(timing), false, &mut out);
                    let expected = if n == 0 { FRAME } else { (FRAME as i64 + direction * LIMIT) as usize };
                    assert_eq!(size, expected);
                    assert!(stretch.pending() <= LONGEST);
                    audio.extend_from_slice(&out[..size]);
                }
                let crossings = audio.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count();
                let hz = crossings as f32 * RATE as f32 / audio.len() as f32;
                assert!((hz - frequency).abs() < 1., "wanted {frequency} Hz, heard {hz} Hz");
                let step = audio.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
                assert!(step < 0.04, "step {step} at {frequency} Hz");
                let tail = stretch.pending();
                assert_eq!(stretch.process(&[0.; FRAME], None, true, &mut out), FRAME + tail);
                assert_eq!(stretch.pending(), 0);
            }
        }
    }
}
