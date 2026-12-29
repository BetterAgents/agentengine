//! Approximate the early part and decay with the parameters of a delay network.
use super::{RATE, Reflection, Table};
use agentengine_core::math::real;
use serde::{Deserialize, Serialize};
use std::f64::consts::{LN_10, TAU};

/// A delay network fitted to the response. The room's own level applies afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fit {
    /// Estimated width, height and depth in metres, from the first gap.
    pub size: [f32; 3],
    /// Seconds to fall by 60 dB at 125 Hz, 1 kHz and 6 kHz.
    pub decay: [f32; 3],
    /// Seconds before the tail begins.
    pub delay: f32,
    /// Combined level of early reflections.
    pub early: f32,
    /// Combined level of the rest.
    pub late: f32,
}

impl Fit {
    pub(super) fn valid(&self) -> bool {
        self.size.iter().all(|x| (0.5..=500.).contains(x))
            && self.decay.iter().all(|x| (0.05..=30.).contains(x))
            && (0. ..=0.25).contains(&self.delay)
            && [self.early, self.late].iter().all(|x| (0. ..=4.).contains(x))
            && self.early + self.late > 0.
    }

    fn new(delay: f32, decay: [f32; 3], early: f64, late: f64) -> Self {
        // A single measurement cannot recover three dimensions. Use a room with
        // the shortest round trip set by the first clear reflection.
        let delay = delay.clamp(0., 0.25);
        let height = (delay * 343.).max(1.);
        let size = [1.6 * height, height, 2. * height];
        Self { size, delay, decay, early: early.sqrt().min(4.) as f32, late: late.sqrt().min(4.) as f32 }
    }

    pub(super) fn recording(samples: &[[f32; 2]], attack: usize) -> Self {
        let peak = samples.iter().flatten().map(|x| x.abs()).fold(0., f32::max);
        // Allow one millisecond for the impulse, if it has stayed, and its resampling.
        let gap = samples
            .iter()
            .enumerate()
            .skip(attack + RATE as usize / 1000)
            .find(|(_, frame)| frame.iter().any(|x| x.abs() >= peak * 0.03))
            .map_or(0., |(i, _)| (i - attack) as f32 / RATE as f32);
        let noisy = noise(samples).is_some();
        let decay = [125., 1000., 6000.].map(|hz| band_decay(samples, hz, noisy));
        // Where noise covers a whole band, that one falls like the others.
        let heard = decay.iter().flatten();
        let usual = heard.clone().sum::<f32>() / heard.count().max(1) as f32;
        let decay = decay.map(|time| time.unwrap_or(usual.max(0.05)));
        let energy = |f: &[[f32; 2]]| f.iter().flatten().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        let (first, rest) = samples.split_at(samples.len().min(attack + RATE as usize / 20));
        let (early, late) = (energy(first), energy(rest));
        // The recording renderer sets the total impulse energy of the two ears to 0.25.
        let scale = 0.25 / (early + late);
        Self::new(gap, decay, early * scale, late * scale)
    }

    pub(super) fn baked(table: &Table) -> Self {
        let mut gap = f32::INFINITY;
        let (mut first, mut rest) = (0., 0.);
        // Use the exact integer ranges the renderer visits, especially where
        // the first late bin starts at frame 9600 and a shorter bake is silent.
        let frames = ((table.seconds * RATE as f32).round() as usize).max(1);
        let level = |v: u8| if v == 0 { 0. } else { real::pow(10., (-96. + 0.376 * f64::from(v)) / 10.) };
        let mut bands = [0.; 4];
        for (band, hz) in [125., 500., 2000., 8000.].into_iter().enumerate() {
            let mut curve = Vec::with_capacity(112);
            let mut start = 0;
            let mut push = |end: usize, power: f64| {
                let end = end.min(frames);
                if end > start {
                    let time = start as f64 / f64::from(RATE);
                    curve.push((time, power * (end - start) as f64 / (0.01 * f64::from(RATE))));
                    if power > 0. {
                        gap = gap.min(time as f32);
                    }
                    start = end;
                }
            };
            for (i, row) in table.early[band].iter().enumerate() {
                push((i + 1) * RATE as usize / 100, row.iter().copied().map(level).sum());
            }
            let mut t = 0.2 * f64::from(RATE);
            for &v in &table.late[band] {
                t *= 1.0435;
                push(t.round() as usize, level(v));
            }
            bands[band] = decay(&curve, 0.).unwrap_or(0.05);
            // The two filtered noise carriers together contribute this much
            // energy for each 10 ms of a bin at unit level.
            let a = 0.5 * real::sin(TAU * hz / f64::from(RATE));
            for (time, power) in curve {
                let energy = power * a / (1. + a);
                if time < 0.05 { first += energy } else { rest += energy }
            }
        }
        // Taps reaching the same sample from the same direction add as amplitudes
        // before the crossover and pan. Splitting one return must not make it quieter.
        let frame = |tap: &Reflection| (tap.delay * RATE as f32).round() as usize;
        let mut arrivals: Vec<Reflection> = Vec::new();
        for &tap in &table.reflections {
            if let Some(own) = arrivals.iter_mut().find(|own| frame(own) == frame(&tap) && own.from == tap.from) {
                own.delay = own.delay.min(tap.delay);
                for (sum, gain) in own.gain.iter_mut().zip(tap.gain) {
                    *sum += gain;
                }
            } else {
                arrivals.push(tap);
            }
        }
        for tap in arrivals {
            let energy = reflection_power(tap.gain);
            if energy > 0. {
                gap = gap.min(tap.delay);
                first += energy;
            }
        }
        let times = [bands[0], (bands[1] + bands[2]) * 0.5, bands[3]];
        Self::new(gap, times, first, rest)
    }
}

// The mixer crosses over at 250, 1000 and 4000 Hz with three one-pole low passes.
// Each impulse is p*(1-p)^n. Sum all pairwise products as geometric series, including
// the direct signal (p = 1). The two pan gains together preserve the resulting energy.
fn reflection_power(gain: [f32; 4]) -> f64 {
    let [a, b, c, d] = gain;
    let weights = [a - b, b - c, c - d, d].map(f64::from);
    let poles = [250., 1000., 4000.].map(|hz| f64::from(1. - real::expf(-std::f32::consts::TAU * hz / RATE as f32)));
    let parts = [poles[0], poles[1], poles[2], 1.].into_iter().zip(weights);
    let mut power = 0.;
    for (p, a) in parts.clone() {
        for (q, b) in parts.clone() {
            power += a * b * p * q / (p + q - p * q);
        }
    }
    power
}

// Two band-pass sections reject the longer tail of a neighbouring band. Keep
// the ears separate until after squaring, including in anti-phase recordings.
fn band_decay(samples: &[[f32; 2]], hz: f64, noisy: bool) -> Option<f32> {
    let turn = TAU * hz / f64::from(RATE);
    let alpha = real::sin(turn) / 2.4;
    let [a, b, g] = [2. * real::cos(turn), alpha - 1., alpha].map(|x| x / (1. + alpha));
    let mut filters = [[[0.; 4]; 2]; 2];
    let mut curve = Vec::new();
    for (i, chunk) in samples.chunks(BIN).enumerate() {
        let mut power = 0.;
        for pair in chunk {
            for (&sample, ear) in pair.iter().zip(&mut filters) {
                let mut x = f64::from(sample);
                for [x1, x2, y1, y2] in ear {
                    let y = g * (x - *x2) + a * *y1 + b * *y2;
                    (*x2, *x1, *y2, *y1) = (*x1, x, *y1, y);
                    x = y;
                }
                power += x * x;
            }
        }
        curve.push((i as f64 * 0.005, power));
    }
    if !noisy {
        return Some(decay(&curve, 0.).unwrap_or(0.05));
    }
    // Take the noise off, and stop at the last 50 ms that stand 6 dB above it.
    const WINDOW: usize = 10;
    let end = curve.len() - curve.len() / 10;
    let floor = curve[end..].iter().map(|&(_, power)| power).sum::<f64>() / (curve.len() - end) as f64;
    let sum = |part: &[(f64, f64)]| part.iter().map(|&(_, power)| power).sum::<f64>();
    let last = curve.chunks_exact(WINDOW).rposition(|part| sum(part) > 4. * floor * WINDOW as f64)?;
    curve.truncate((last + 1) * WINDOW);
    curve.iter_mut().for_each(|(_, power)| *power -= floor);
    // Under the noise the echo goes on falling in the same way. That belongs to the sum, so
    // begin without it and let the time and the rest settle each other.
    let edge = sum(&curve[last * WINDOW..]);
    let mut time = decay(&curve, 0.)?;
    for _ in 0..8 {
        let fall = 6. * LN_10 * 0.05 / f64::from(time);
        time = decay(&curve, edge / (real::exp(fall) - 1.))?;
    }
    Some(time)
}

const BIN: usize = RATE as usize / 200;

/// The mean power of a sample in the last tenth of a recording, if that is noise. Noise goes on
/// where an echo falls: from the tenth before it, by less than half of what is usual in this recording.
pub(super) fn noise(samples: &[[f32; 2]]) -> Option<f64> {
    let part = samples.len() / 10;
    if part < BIN {
        return None;
    }
    let power = |part: &[[f32; 2]]| part.iter().flatten().map(|&x| f64::from(x).powi(2)).sum::<f64>();
    let parts: Vec<_> = samples.rchunks_exact(part).map(power).collect();
    let (last, before) = (parts[0], parts[1]);
    let loudest = parts.iter().copied().fold(0., f64::max);
    if last == 0. || last > 2. * before {
        return None;
    }
    let usual = real::log(loudest / last) / 9.;
    (real::log(before / last) < 0.5 * usual).then(|| last / (2 * part) as f64)
}

// Fit the slope of the backward-integrated energy between -5 and -35 dB. `after` is what
// follows the curve. Skip the direct impulse. A lone return may have no measurable slope.
fn decay(curve: &[(f64, f64)], after: f64) -> Option<f32> {
    let tail = |&&(t, _): &&(f64, f64)| t >= 0.01;
    let total = curve.iter().filter(tail).map(|&(_, power)| power).sum::<f64>() + after;
    let mut remaining = after;
    let (mut n, mut x, mut y, mut xx, mut xy) = (0., 0., 0., 0., 0.);
    for &(time, power) in curve.iter().rev().filter(tail) {
        remaining += power;
        if remaining > total * 0.316228 {
            break;
        }
        if remaining <= total * 0.000316228 {
            continue;
        }
        let log = real::log(remaining);
        n += 1.;
        x += time;
        y += log;
        xx += time * time;
        xy += time * log;
    }
    let fall = x * y - n * xy;
    if n < 3. || fall <= 0. {
        return None;
    }
    Some((6. * LN_10 * (n * xx - x * x) / fall).clamp(0.05, 30.) as f32)
}
