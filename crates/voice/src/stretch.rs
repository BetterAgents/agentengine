//! Time scale speech by joining matching waves at their original sample rate.
use crate::{FRAME, RATE};

const OVERLAP: usize = RATE as usize / 200; // 5 ms
const LONGEST: usize = 3 * OVERLAP;
const LIMIT: i64 = (FRAME * 15 / 100) as i64;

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

    /// Correct toward the target without hunting. Concealment has no timing
    /// request, so five missing packets still give exactly 100 ms of filling.
    pub fn process(
        &mut self,
        input: &[f32; FRAME],
        timing: Option<(i64, i64)>,
        last: bool,
        out: &mut [f32; 2 * FRAME],
    ) -> usize {
        self.audio.copy_within(FRAME.., 0);
        self.audio[FRAME..].copy_from_slice(input);
        if let Some((delay, target)) = timing {
            let error = target - delay;
            // A fast device can exhaust the minimum reserve before the
            // difference reaches a packet. Leave a step each for arrival
            // quantization and writing to the ear.
            if delay < FRAME as i64 {
                self.adjusting = 1;
            } else if error.abs() > FRAME as i64 {
                self.adjusting = error.signum();
            } else if error * self.adjusting <= OVERLAP as i64 {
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
            old - self.period(old, true)
        } else if old + len + LONGEST < self.audio.len() {
            old + self.period(old, false)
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
    fn period(&self, old: usize, repeat: bool) -> usize {
        let wave = &self.audio[old..old + OVERLAP];
        let energy = wave.iter().map(|v| v * v).sum::<f32>();
        let mut best = (f32::NEG_INFINITY, OVERLAP);
        for lag in OVERLAP..=LONGEST {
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
    fn no_correction_inside_one_packet_and_silence_is_finite() {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        for error in [0, FRAME as i64, -(FRAME as i64)] {
            let input = std::array::from_fn(|i| i as f32 / FRAME as f32);
            assert_eq!(stretch.process(&input, Some((2000, 2000 + error)), false, &mut out), FRAME);
            assert_eq!(out[..FRAME], input);
        }
        for _ in 0..12 {
            stretch.process(&[0.; FRAME], Some((2000, 5000)), false, &mut out);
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
                    let size = stretch.process(&input, Some((4000, 4000 + direction * 3000)), false, &mut out);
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
