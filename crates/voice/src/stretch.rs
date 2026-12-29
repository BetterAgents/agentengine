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
    // A join may span an early read and the next render. Its correction
    // belongs only to playback, never to the waves searched for a match.
    offset: f32,
    fade: usize,
    // Unplayed end of the preceding packet. A 10 ms pitch period can be
    // repeated once, then paid out over several 3 ms adjustments.
    pending: usize,
    // Unused part of the 15% allowance for the most recent packet.
    extension: usize,
    // Remaining growth across this talkspurt, including early reads.
    // A negative balance must be repaid by the next packet, even at last.
    allowance: i64,
    adjusting: i64,
    started: bool,
}

impl Default for Stretch {
    fn default() -> Self {
        Self {
            audio: [0.; 2 * FRAME],
            offset: 0.,
            fade: 0,
            pending: 0,
            extension: 0,
            allowance: 0,
            adjusting: 0,
            started: false,
        }
    }
}

impl Stretch {
    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Release a saved tail. Before the next packet can have arrived,
    /// a larger read can also use the previous packet's remaining stretch.
    pub fn take<'a>(&mut self, count: usize, room: i64, out: &'a mut [f32]) -> Option<&'a mut [f32]> {
        let out = out.get_mut(..count)?;
        // A following packet earns LIMIT and can give up at most LIMIT
        // more by shortening. A read must leave that option open.
        if count > (self.allowance + 2 * LIMIT) as usize {
            return None;
        }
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
            // Align the waves at the last sample already sent.
            let start = self.audio.len() - self.pending;
            self.offset = self.audio[end - 1] - self.audio[start - 1];
            self.fade = OVERLAP;
        }
        let start = self.audio.len() - self.pending;
        self.pending = self.pending.checked_sub(count)?;
        self.allowance -= count as i64;
        self.extension = self.extension.saturating_sub(count);
        out.copy_from_slice(&self.audio[start..start + count]);
        self.correct(out);
        Some(out)
    }

    fn correct(&mut self, out: &mut [f32]) {
        for sample in out.iter_mut().take(self.fade) {
            self.fade -= 1;
            let fade = self.fade as f32 / OVERLAP as f32;
            *sample = (*sample + self.offset * fade).clamp(-1., 1.);
        }
    }

    /// Correct toward the target without hunting. Concealment requests no
    /// new adjustment, but still accounts for audio sent on an early read.
    pub fn process(
        &mut self,
        input: &[f32; FRAME],
        timing: Option<Timing>,
        last: bool,
        out: &mut [f32; 2 * FRAME],
    ) -> usize {
        self.audio.copy_within(FRAME.., 0);
        self.audio[FRAME..].copy_from_slice(input);
        let mut needed = 0;
        let mut longest = 0;
        if let Some(Timing { delay, target, reserve, tail, uncertainty }) = timing
            && !last
        {
            let error = target - delay;
            // Repeating a wave commits its full length, even though only
            // part of it reaches the sink in this step. Count the tail too.
            let room = error + FRAME as i64 - self.pending as i64 - uncertainty;
            longest = room.clamp(0, LONGEST as i64) as usize;
            needed = tail.saturating_sub(self.pending);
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
            if self.adjusting > 0 && self.pending < LIMIT as usize && longest < OVERLAP {
                self.adjusting = 0;
            }
        } else {
            self.adjusting = 0;
        }
        let requested = if last {
            FRAME + self.pending
        } else if self.started {
            (FRAME as i64 + self.adjusting * LIMIT) as usize
        } else {
            FRAME
        };

        let available = FRAME as i64 + LIMIT + self.allowance;
        let len = requested.min(available as usize);
        let old = FRAME - self.pending;
        // Even a tail that covers this adjustment can be too short
        // for the next read. Keep at most LONGEST samples for later.
        let growth = len.saturating_sub(FRAME);
        let longest = longest.min(LONGEST + growth - self.pending);
        let start = if last {
            // Keep the end of the final packet. If the full repeated
            // period would run long, join across its excess below.
            self.audio.len() - len
        } else if growth > 0 && (growth > self.pending || needed > 0) && longest >= OVERLAP {
            let shortest = needed.clamp(OVERLAP, longest);
            old - self.period(old, true, shortest..=longest)
        } else if old + len + LONGEST < self.audio.len() {
            old + self.period(old, false, OVERLAP..=LONGEST)
        } else {
            old
        };
        // Continue the outgoing wave's correction before mixing in the
        // new match. The incoming wave always uses the original samples.
        out[..OVERLAP].copy_from_slice(&self.audio[old..old + OVERLAP]);
        self.correct(&mut out[..OVERLAP]);
        if old != start {
            for (i, sample) in out[..OVERLAP].iter_mut().enumerate() {
                let mix = (i + 1) as f32 / OVERLAP as f32;
                *sample = *sample * (1. - mix) + self.audio[start + i] * mix;
            }
        }
        out[OVERLAP..len].copy_from_slice(&self.audio[start + OVERLAP..start + len]);
        self.pending = self.audio.len() - start - len;
        // A whole saved tail is the most we could ever drain.
        self.allowance = if last { 0 } else { (available - len as i64).min(LONGEST as i64) };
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

    fn early_read(period: f32, phase: f32, count: usize, packets: usize) -> Vec<f32> {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        let mut audio = Vec::new();
        for n in 0..packets {
            let input =
                std::array::from_fn(|i| 0.5 * (std::f32::consts::TAU * (n * FRAME + i) as f32 / period + phase).sin());
            let timing = Timing { delay: FRAME as i64, target: FRAME as i64, ..Timing::default() };
            let len = stretch.process(&input, Some(timing), n + 1 == packets, &mut out);
            audio.extend_from_slice(&out[..len]);
            if n + 2 == packets {
                audio.extend_from_slice(stretch.take(count, FRAME as i64, &mut out).unwrap());
            }
        }
        assert_eq!(stretch.pending(), 0);
        audio
    }

    #[test]
    fn a_wave_longer_than_the_search_window_does_not_jump_at_an_early_read() {
        let audio = early_read(800., 0., 64, 3);
        let step = (audio[2 * FRAME] - audio[2 * FRAME - 1]).abs();
        assert!(step < 0.01, "step {step}");
    }

    fn repeat_after_silence(onset: usize, period: usize, reads: &[usize]) -> Vec<f32> {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        let mut audio = Vec::new();
        let input = |n: usize| {
            std::array::from_fn(|i| {
                let t = (n * FRAME + i).saturating_sub(onset);
                0.5 * (std::f32::consts::TAU * t as f32 / period as f32).sin()
            })
        };
        for n in 0..2 {
            let timing = Timing { delay: FRAME as i64, target: FRAME as i64, ..Timing::default() };
            assert_eq!(stretch.process(&input(n), Some(timing), false, &mut out), FRAME);
            audio.extend_from_slice(&out[..FRAME]);
        }
        let history = stretch.audio;
        for &count in reads {
            audio.extend_from_slice(stretch.take(count, 960, &mut out).unwrap());
            assert!(stretch.audio == history, "early read changed the search history");
        }
        let timing = Timing { delay: 577, target: 960, reserve: 1504, tail: 447, uncertainty: 447 };
        let len = stretch.process(&input(2), Some(timing), false, &mut out);
        assert_eq!(len, FRAME + LIMIT as usize);
        let step = out[..len].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        assert!(step < 0.16, "step {step} inside the following block, onset {onset}, period {period}");
        audio.extend_from_slice(&out[..len]);
        let last = stretch.process(&input(3), None, true, &mut out);
        audio.extend_from_slice(&out[..last]);
        assert!(audio.len() <= 4 * (FRAME + LIMIT as usize));
        assert!(audio.windows(2).all(|w| (w[1] - w[0]).abs() < 0.16), "onset {onset}, period {period}");
        audio
    }

    #[test]
    fn a_repeat_after_silence_does_not_replay_the_early_read_correction() {
        // The first repetition starts at the end of silence. The next
        // match crosses the same sample well inside its output block.
        let whole = repeat_after_silence(1680, 320, &[64]);
        let third = &whole[2 * FRAME + 64..3 * FRAME + 64 + LIMIT as usize];
        assert!(third.windows(2).all(|w| (w[1] - w[0]).abs() < 0.02));
        assert!(whole == repeat_after_silence(1680, 320, &[1, 11, 52]));
    }

    #[test]
    fn moving_the_start_of_speech_across_the_match_keeps_every_join_smooth() {
        for onset in [1200, 1440, 1600, 1679, 1680, 1681, 1840, 1919, 1920, 1921] {
            for period in [64, 109, 173, 240, 320, 384, 560, 720, 800, 1280] {
                repeat_after_silence(onset, period, &[1]);
                let whole = repeat_after_silence(onset, period, &[LIMIT as usize]);
                let split = repeat_after_silence(onset, period, &[64, LIMIT as usize - 64]);
                assert!(whole == split, "onset {onset}, period {period}");
            }
        }
    }

    #[test]
    fn the_last_packet_includes_early_reads_in_the_duration_limit() {
        let audio = early_read(800., 0., 64, 3);
        assert_eq!(audio.len(), 3 * (FRAME + LIMIT as usize));
    }

    #[test]
    fn short_and_long_waves_join_smoothly_and_keep_the_end_of_the_last_packet() {
        for period in [64., 109., 173., 239., 240., 275., 384., 560., 719., 720., 721., 800., 960., 1280., 1600.] {
            for phase in [0., 0.7, 1.57, 3.1] {
                for count in [1, 64, 128, LIMIT as usize] {
                    for packets in [2, 3, 6] {
                        let audio = early_read(period, phase, count, packets);
                        let step = audio.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
                        assert!(
                            step < 0.16,
                            "step {step}, period {period}, phase {phase}, read {count}, packets {packets}"
                        );
                        assert!(audio.len() >= packets * FRAME + count);
                        assert!(audio.len() <= packets * (FRAME + LIMIT as usize));
                        let last = (packets * FRAME - 1) as f32;
                        assert_eq!(*audio.last().unwrap(), 0.5 * (std::f32::consts::TAU * last / period + phase).sin());
                    }
                }
            }
        }
    }

    #[test]
    fn each_talkspurt_earns_its_own_stretch_allowance() {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        for packets in [8, 3, 2, 5] {
            let mut samples = 0;
            for n in 0..packets {
                let input = std::array::from_fn(|i| {
                    let at = (n * FRAME + i) % LONGEST;
                    (std::f32::consts::TAU * at as f32 / LONGEST as f32).sin()
                });
                let timing = Timing { delay: FRAME as i64, target: FRAME as i64, ..Timing::default() };
                samples += stretch.process(&input, Some(timing), n + 1 == packets, &mut out);
                if n + 2 == packets {
                    samples += stretch.take(64, FRAME as i64, &mut out).unwrap().len();
                }
            }
            assert_eq!(samples, packets * FRAME + LONGEST.min(packets * LIMIT as usize));
            assert_eq!(stretch.pending(), 0);
            assert!(stretch.take(1, FRAME as i64, &mut out).is_none());
        }
    }

    #[test]
    fn a_partial_wave_must_cover_both_the_adjustment_and_the_next_read() {
        for period in [312, 356] {
            let mut stretch = Stretch::default();
            let mut out = [0.; 2 * FRAME];
            let mut audio = Vec::new();
            let input = |n: usize| {
                std::array::from_fn(|i| {
                    let at = (n * FRAME + i) % period;
                    0.5 * (std::f32::consts::TAU * at as f32 / period as f32).sin()
                })
            };
            for n in 0..3 {
                // After a 768-sample callback we may still need 96 samples
                // beyond the 144 used to extend this packet.
                let tail = if n == 2 { 240 } else { 0 };
                let timing = Timing { delay: 784, target: FRAME as i64, reserve: 1504, tail, ..Timing::default() };
                let len = stretch.process(&input(n), Some(timing), false, &mut out);
                audio.extend_from_slice(&out[..len]);
                if n == 1 {
                    assert!((LIMIT as usize..240).contains(&stretch.pending()));
                }
            }
            audio.extend_from_slice(stretch.take(96, 960, &mut out).unwrap());
            let len = stretch.process(&input(3), None, true, &mut out);
            audio.extend_from_slice(&out[..len]);
            assert!(audio.len() <= 4 * (FRAME + LIMIT as usize));
            assert!(audio.windows(2).all(|w| (w[0] - w[1]).abs() < 0.04));
        }
    }

    #[test]
    fn a_large_early_read_can_be_repaid_even_if_the_next_packet_is_last() {
        let mut stretch = Stretch::default();
        let mut out = [0.; 2 * FRAME];
        let input = [0.25; FRAME];
        let mut samples = 0;
        for _ in 0..2 {
            let timing = Timing { delay: 700, target: FRAME as i64, tail: LONGEST, ..Timing::default() };
            samples += stretch.process(&input, Some(timing), false, &mut out);
        }
        assert!(stretch.take(3 * LIMIT as usize + 1, 0, &mut out).is_none());
        samples += stretch.take(304, 0, &mut out).unwrap().len();
        let len = stretch.process(&input, None, true, &mut out);
        assert_eq!(len, 944);
        assert_eq!(samples + len, 3 * (FRAME + LIMIT as usize));
        assert_eq!(stretch.pending(), 0);
        assert_eq!(out[..len], [0.25; 944]);
    }

    #[test]
    fn an_early_read_repeats_the_full_matching_wave_when_the_budget_allows_it() {
        for (period, count) in [(384, 64), (320, 128), (480, LIMIT as usize), (720, 64)] {
            let mut stretch = Stretch::default();
            let mut out = [0.; 2 * FRAME];
            let frame = |n: usize| {
                std::array::from_fn(|i| {
                    let at = (n * FRAME + i) % period;
                    (std::f32::consts::TAU * at as f32 / period as f32).sin()
                })
            };
            // Five packets can pay for a whole 15 ms period.
            for n in 0..4 {
                let timing = Timing { delay: FRAME as i64, target: FRAME as i64, ..Timing::default() };
                assert_eq!(stretch.process(&frame(n), Some(timing), false, &mut out), FRAME);
            }
            let input = frame(3);
            assert!(stretch.take(count, FRAME as i64, &mut out[..count - 1]).is_none());
            assert!(stretch.take(count, OVERLAP as i64 - 1, &mut out).is_none());
            assert!(stretch.take(LIMIT as usize + 1, FRAME as i64, &mut out).is_none());
            assert_eq!(stretch.pending(), 0);

            let start = FRAME - period;
            let wave = stretch.take(count, period as i64, &mut out).unwrap();
            assert_eq!(wave, &input[start..start + count]);
            assert!((wave[0] - input[FRAME - 1]).abs() < 0.025);
            assert_eq!(stretch.pending(), period - count);
            let next = frame(4);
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
        assert!(stretch.take(1, FRAME as i64, &mut out).is_none());
        let timing = Timing { delay: 0, target: FRAME as i64, ..Timing::default() };
        assert_eq!(stretch.process(&input, Some(timing), false, &mut out), FRAME + LIMIT as usize);
        let tail = stretch.pending();
        assert!(tail > 0);
        assert!(stretch.take(tail + 1, FRAME as i64, &mut out).is_none());
        assert_eq!(stretch.take(tail, 0, &mut out).unwrap().len(), tail);
        assert!(stretch.take(1, FRAME as i64, &mut out).is_none());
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
                assert!(stretch.take(tail + 1, 0, &mut out).is_none());
                audio.extend_from_slice(stretch.take(tail / 2, 0, &mut out).unwrap());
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
                let limit = 101 * (FRAME + LIMIT as usize) - audio.len();
                assert_eq!(stretch.process(&[0.; FRAME], None, true, &mut out), (FRAME + tail).min(limit));
                assert_eq!(stretch.pending(), 0);
            }
        }
    }
}
