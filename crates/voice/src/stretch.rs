//! Time scale speech by joining matching waves at their original sample rate.
use crate::{FRAME, RATE};
use std::ops::RangeInclusive;

const OVERLAP: usize = RATE as usize / 200; // 5 ms
const LONGEST: usize = 3 * OVERLAP;
const LIMIT: i64 = (FRAME * 15 / 100) as i64;

#[derive(Default)]
pub(super) struct Timing {
    pub delay: i64,
    pub target: i64,
    pub reserve: i64,
    pub tail: usize,
    pub uncertainty: i64,
}

pub(super) struct Stretch {
    audio: [f32; 2 * FRAME],
    // Unplayed end of the preceding packet. A 10 ms pitch period can be
    // repeated once, then paid out over several 3 ms adjustments.
    pending: usize,
    // Unused part of the 15% allowance for the most recent packet.
    extension: usize,
    adjusting: i64,
    started: bool,
}

impl Default for Stretch {
    fn default() -> Self {
        Self { audio: [0.; 2 * FRAME], pending: 0, extension: 0, adjusting: 0, started: false }
    }
}

impl Stretch {
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Release a saved tail. Before the next packet can have arrived,
    /// a larger read can also use the previous packet's remaining stretch.
    pub fn take(&mut self, count: usize, room: i64) -> Option<&[f32]> {
        if count > self.pending {
            let room = room - self.pending as i64;
            if count > self.extension || room < OVERLAP as i64 {
                return None;
            }
            // Match the wave ending at the last sample already sent. Play
            // on from its earlier match and carry the rest into process().
            let end = self.audio.len() - self.pending;
            let longest = room.min(LONGEST as i64) as usize;
            self.pending += self.period(end - OVERLAP, true, OVERLAP..=longest);
        }
        let start = self.audio.len() - self.pending;
        self.pending = self.pending.checked_sub(count)?;
        self.extension = self.extension.saturating_sub(count);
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
        let mut repeat = OVERLAP..=LONGEST;
        if let Some(Timing { delay, target, reserve, tail, uncertainty }) = timing {
            let error = target - delay;
            // Repeating a wave commits its full length, even though only
            // part of it reaches the sink in this step. Count the tail too.
            let room = error + FRAME as i64 - self.pending as i64 - uncertainty;
            let longest = room.clamp(OVERLAP as i64, LONGEST as i64) as usize;
            repeat = tail.saturating_sub(self.pending).clamp(OVERLAP, longest)..=longest;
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
            old - self.period(old, true, repeat)
        } else if old + len + LONGEST < self.audio.len() {
            old + self.period(old, false, OVERLAP..=LONGEST)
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
        self.extension = if timing.is_some() && !last && len <= FRAME { LIMIT as usize } else { 0 };
        self.started = !last;
        len
    }

    // Compare five milliseconds at each allowed lag from 5 to 15 ms. Normalizing by
    // both energies penalizes a mismatch in loudness as well as in phase.
    fn period(&self, old: usize, repeat: bool, lags: RangeInclusive<usize>) -> usize {
        let wave = &self.audio[old..old + OVERLAP];
        let energy = wave.iter().map(|v| v * v).sum::<f32>();
        let mut best = (f32::NEG_INFINITY, *lags.start());
        for lag in lags {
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
    fn an_early_read_repeats_one_matching_wave_and_carries_its_tail() {
        for (period, count) in [(384, 64), (320, 128), (480, LIMIT as usize)] {
            let mut stretch = Stretch::default();
            let mut out = [0.; 2 * FRAME];
            let input = std::array::from_fn(|i| (std::f32::consts::TAU * i as f32 / period as f32).sin());
            let timing = Timing { delay: FRAME as i64, target: FRAME as i64, ..Timing::default() };
            assert_eq!(stretch.process(&input, Some(timing), false, &mut out), FRAME);
            assert!(stretch.take(count, OVERLAP as i64 - 1).is_none());
            assert!(stretch.take(LIMIT as usize + 1, FRAME as i64).is_none());
            assert_eq!(stretch.pending(), 0);

            let start = FRAME - period;
            let wave = stretch.take(count, period as i64).unwrap();
            assert_eq!(wave, &input[start..start + count]);
            assert!((wave[0] - input[FRAME - 1]).abs() < 0.025);
            assert_eq!(stretch.pending(), period - count);
            let next = [0.25; FRAME];
            let len = stretch.process(&next, None, true, &mut out);
            assert_eq!(len, FRAME + period - count);
            assert_eq!(out[..period - count], input[start + count..]);
            assert_eq!(out[period - count..len], next);
            assert_eq!(stretch.pending(), 0);
        }
    }

    #[test]
    fn a_read_cannot_stretch_concealment_or_an_already_extended_packet() {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        let input = [0.25; FRAME];
        stretch.process(&input, None, false, &mut out);
        assert!(stretch.take(1, FRAME as i64).is_none());
        let timing = Timing { delay: 0, target: FRAME as i64, ..Timing::default() };
        assert_eq!(stretch.process(&input, Some(timing), false, &mut out), FRAME + LIMIT as usize);
        let tail = stretch.pending();
        assert!(tail > 0);
        assert!(stretch.take(tail + 1, FRAME as i64).is_none());
        assert_eq!(stretch.take(tail, 0).unwrap().len(), tail);
        assert!(stretch.take(1, FRAME as i64).is_none());
    }

    #[test]
    fn releasing_a_partial_wave_early_preserves_every_sample_and_the_delay_budget() {
        let play = |early| {
            let mut stretch = Stretch::default();
            let mut out = [0.; FRAME * 2];
            let mut audio = Vec::new();
            let input = std::array::from_fn(|i| (std::f32::consts::TAU * i as f32 / 560.).sin());
            let delay = 1503;
            for _ in 0..2 {
                let timing = Timing { delay, target: FRAME as i64, reserve: 1504, ..Timing::default() };
                let n = stretch.process(&input, Some(timing), false, &mut out);
                audio.extend_from_slice(&out[..n]);
            }
            let tail = stretch.pending();
            assert!(tail > 0);
            assert!(delay as usize + audio.len() - 2 * FRAME + tail <= 2 * FRAME);
            if early {
                assert!(stretch.take(tail + 1, 0).is_none());
                audio.extend_from_slice(stretch.take(tail / 2, 0).unwrap());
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
            let timing = Timing { delay: 1250, target: FRAME as i64, reserve: 1504, uncertainty, ..Timing::default() };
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
            let timing = Timing { delay: 2000, target: 2000 + error, ..Timing::default() };
            assert_eq!(stretch.process(&input, Some(timing), false, &mut out), FRAME);
            assert_eq!(out[..FRAME], input);
        }
        for _ in 0..12 {
            let timing = Timing { delay: 2000, target: 5000, ..Timing::default() };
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
                    let timing = Timing { delay: 4000, target: 4000 + direction * 3000, ..Timing::default() };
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
