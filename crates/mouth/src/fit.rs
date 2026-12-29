//! Lowest cost path through a line, with a pause of any length between words.
use crate::spectrum::Frame;
use crate::words::Part;
use agentengine_core::{Fault, Result, math::real};

// A starting point for each sound: relative dB, high/low dB, and the centres of
// the first two formant regions. Learn the twelve narrower bands from this voice.
const FIRST: [[f32; 4]; 15] = [
    [-45., -8., 0.45, 0.50],
    [-16., -22., 0.25, 0.35],
    [-22., -6., 0.40, 0.55],
    [-18., -12., 0.35, 0.50],
    [-20., -8., 0.35, 0.60],
    [-22., -12., 0.40, 0.60],
    [-14., -1., 0.40, 0.75],
    [-15., 3., 0.40, 0.70],
    [-10., -20., 0.28, 0.50],
    [-7., -20., 0.45, 0.40],
    [-3., -18., 0.70, 0.40],
    [-3., -16., 0.55, 0.65],
    [-6., -14., 0.33, 0.85],
    [-3., -22., 0.55, 0.25],
    [-6., -24., 0.38, 0.25],
];
const WIDTH: [f32; 4] = [6.0, 6.0, 0.12, 0.15];

#[derive(Default, Clone, Copy)]
struct Sound {
    sum: [f32; 16],
    count: f32,
}

fn cost(frame: &Frame, class: usize, sound: Sound, quiet: f32) -> f32 {
    let x = &frame.values;
    if class == 0 {
        let d = (x[0] - quiet).max(0.0) / 4.0;
        return 1.0 + (d * d).min(14.0) + (x[0] + 6.0).clamp(0.0, 6.0);
    }
    let mut score = 0.0;
    for k in 0..4 {
        let mean = (10.0 * FIRST[class][k] + sound.sum[k]) / (10.0 + sound.count);
        let d = (x[k] - mean) / WIDTH[k];
        score += (d * d).min(9.0);
    }
    if sound.count > 0.0 {
        for k in 4..16 {
            let d = (x[k] - sound.sum[k] / sound.count) / 18.0;
            score += (d * d).min(2.0);
        }
    }
    score
}

pub(crate) struct Path {
    pub times: Vec<usize>,
    pub costs: Vec<f32>,
}

const MAX: usize = 40;

/// A row holds the best cost of finishing a given sound at each time.
/// Keep only the last row of costs, plus lengths for tracing the winner back.
pub(crate) fn fit(frames: &[Frame], parts: &[Part], rounds: usize) -> Result<Path> {
    let n = frames.len();
    if n < parts.iter().filter(|p| p.shape != 0).count() * 2 {
        return Err(Fault::new("more sounds than can fit in the recording")
            .fix("check the language and use the words spoken in this file"));
    }
    if n > u16::MAX as usize || (n + 1) * parts.len() > 8_000_000 {
        return Err(
            Fault::new("too much speech for one line").fix("split the recording and its text into shorter lines")
        );
    }
    let mut levels: Vec<_> = frames.iter().map(|f| f.values[0]).collect();
    levels.sort_unstable_by(f32::total_cmp);
    let quiet = levels[n / 6].clamp(-38.0, -29.0);
    let mut active = vec![0.0; n + 1];
    for (t, frame) in frames.iter().enumerate() {
        active[t + 1] = active[t] + ((frame.values[0] - quiet - 2.0) / 8.0).clamp(0.0, 1.0);
    }
    let total = parts.iter().map(|p| p.length).sum::<f32>();
    let pace = (active[n] / total).clamp(0.6, 1.8);
    let mut prefix = vec![vec![0.0; n + 1]; 15];
    let mut lengths = vec![0u16; (n + 1) * parts.len()];
    let mut times = vec![n; parts.len() + 1];
    let mut voice = [Sound::default(); 15];
    for _ in 0..rounds {
        for (c, sum) in prefix.iter_mut().enumerate() {
            for (t, frame) in frames.iter().enumerate() {
                sum[t + 1] = sum[t] + cost(frame, c, voice[c], quiet);
            }
        }
        let mut prev = vec![f32::INFINITY; n + 1];
        let mut next = prev.clone();
        prev[0] = 0.0;
        let mut done = 0.0;
        for (part, lengths) in parts.iter().zip(lengths.chunks_exact_mut(n + 1)) {
            let sum = &prefix[part.shape as usize];
            let penalty: [f32; MAX + 1] = std::array::from_fn(|i| {
                if i < 2 || part.shape == 0 {
                    return 0.0;
                }
                let ratio = i as f32 / (part.length * pace);
                let log = real::logf(ratio);
                8.0 * log * log + 6.0 * (ratio - 1.0) * (ratio - 1.0)
            });
            let mut pause = (f32::INFINITY, 0);
            done += part.length;
            for t in 0..=n {
                let mut best = (f32::INFINITY, 0);
                if part.shape == 0 {
                    // All starts of a pause pay the same fee. Keep the best as
                    // it becomes eligible, even for seconds of trailing silence.
                    if t >= 2 && prev[t - 2] - sum[t - 2] < pause.0 {
                        pause = (prev[t - 2] - sum[t - 2], t - 2);
                    }
                    best = (pause.0 + 1.0, t - pause.1);
                } else {
                    for len in 2..=MAX.min(t) {
                        let value = prev[t - len] - sum[t - len] + penalty[len];
                        if value < best.0 {
                            best = (value, len);
                        }
                    }
                }
                let edge = frames.get(t).map_or(0.0, |f| 0.5 * f.change);
                next[t] = best.0 + sum[t] - edge;
                lengths[t] = best.1 as u16;
                if part.shape == 0 {
                    if prev[t] < next[t] {
                        next[t] = prev[t];
                        lengths[t] = 0;
                    }
                    // A soft check on the pace through spoken frames only. A long
                    // pause should not push the next words to the end of the file.
                    let drift = (active[t] - active[n] * done / total) / 10.0;
                    next[t] += drift * drift;
                }
            }
            std::mem::swap(&mut prev, &mut next);
        }
        voice = [Sound::default(); 15];
        for i in (0..parts.len()).rev() {
            let end = times[i + 1];
            times[i] = end - lengths[i * (n + 1) + end] as usize;
            let sound = &mut voice[parts[i].shape as usize];
            for frame in &frames[times[i]..end] {
                sound.count += 1.0;
                for (sum, value) in sound.sum.iter_mut().zip(frame.values) {
                    *sum += value;
                }
            }
        }
    }
    let costs = parts
        .iter()
        .zip(times.windows(2))
        .map(|(part, span)| {
            let sum = &prefix[part.shape as usize];
            sum[span[1]] - sum[span[0]]
        })
        .collect();
    Ok(Path { times, costs })
}
