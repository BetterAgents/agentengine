//! One window per 10 ms. Keep the two vowel regions, the hiss and the loudness
//! separately from the colour of this particular voice.
use agentengine_core::math::real;
use std::f32::consts::{LN_10, TAU};
use std::sync::LazyLock;

const N: usize = 512;
const EDGES: [usize; 25] = [
    80, 160, 240, 320, 400, 480, 560, 650, 750, 860, 990, 1140, 1300, 1480, 1680, 1910, 2160, 2460, 2810, 3230, 3750,
    4380, 5160, 6220, 7800,
];

pub(crate) struct Frame {
    pub values: [f32; 16],
    pub change: f32,
    bands: [f32; 24],
}

fn db(power: f32) -> f32 {
    (10.0 / LN_10) * real::logf(power.max(1e-12))
}

/// The squared magnitudes of a real signal, windowed about the middle of the step.
fn spectrum(samples: &[f32], center: usize, stride: usize) -> [f32; N / 2] {
    static WINDOW: LazyLock<[f32; N]> =
        LazyLock::new(|| std::array::from_fn(|i| 0.5 - 0.5 * real::cosf(TAU * i as f32 / N as f32)));
    static ROTATE: LazyLock<[(f32, f32); N / 2]> =
        LazyLock::new(|| std::array::from_fn(|i| real::sincosf(-TAU * i as f32 / N as f32)));

    let mut bins = [(0.0, 0.0); N];
    for (i, &weight) in WINDOW.iter().enumerate() {
        if let Some(at) = (center + i * stride).checked_sub(N / 2 * stride)
            && let Some(group) = samples.get(at..at + stride)
        {
            let reversed = i.reverse_bits() >> (usize::BITS - N.ilog2());
            bins[reversed].0 = weight * group.iter().sum::<f32>() / stride as f32;
        }
    }
    let mut size = 2;
    while size <= N {
        for chunk in bins.chunks_exact_mut(size) {
            let (left, right) = chunk.split_at_mut(size / 2);
            for (k, (a, b)) in left.iter_mut().zip(right).enumerate() {
                let (sin, cos) = ROTATE[k * (N / size)];
                let (x, y) = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                *b = (a.0 - x, a.1 - y);
                *a = (a.0 + x, a.1 + y);
            }
        }
        size *= 2;
    }
    std::array::from_fn(|i| bins[i].0 * bins[i].0 + bins[i].1 * bins[i].1)
}

pub(crate) fn listen(samples: &[f32], rate: usize) -> Vec<Frame> {
    // Average neighbouring samples at high rates so that the window still hears a vowel.
    let stride = (rate / 16000).max(1);
    let bin = |hz: usize| (hz * N * stride / rate).min(N / 2);
    let edges = EDGES.map(bin);
    let steps = samples.len() * 100 / rate;
    let mut out = Vec::with_capacity(steps);
    for t in 0..steps {
        let power = spectrum(samples, (2 * t + 1) * rate / 200, stride);
        let band = |lo, hi| power[bin(lo)..bin(hi)].iter().sum::<f32>();
        let middle = |lo, hi| {
            let part = &power[bin(lo)..bin(hi)];
            let (mut sum, mut moment) = (1e-9, 0.0);
            for (i, &p) in part.iter().enumerate() {
                let amplitude = p.sqrt();
                sum += amplitude;
                moment += i as f32 * amplitude;
            }
            moment / (sum * part.len().max(1) as f32)
        };
        let mut values = [0.0; 16];
        values[0] = db(band(80, 7800));
        values[1] = db(band(3000, 7800)) - db(band(100, 3000));
        values[2] = middle(200, 1000);
        values[3] = middle(800, 2800);
        let bands = std::array::from_fn(|i| db(power[edges[i]..edges[i + 1]].iter().sum()));
        for i in 0..12 {
            let level = db(power[edges[2 * i]..edges[2 * i + 2]].iter().sum());
            values[4 + i] = (level - values[0]).max(-45.0);
        }
        out.push(Frame { values, change: 0.0, bands });
    }
    let mut levels: Vec<_> = out.iter().map(|f| f.values[0]).collect();
    levels.sort_unstable_by(f32::total_cmp);
    // A word surrounded by silence can be shorter than five percent of the file.
    // A few active windows count, but one loud click must not set the scale.
    let peak = levels[steps * 95 / 100].max(levels[steps.saturating_sub(3)] - 18.0);
    // A constant background lifts the hiss band most. Estimate its energy on
    // the quietest frames before measuring the balance of highs and lows.
    let noise = levels[steps / 16].min(peak - 23.0);
    for t in 0..steps {
        let (a, b) = (&out[t.saturating_sub(1)].bands, &out[(t + 1).min(steps - 1)].bands);
        let change = a.iter().zip(b).map(|(x, y)| (x.max(peak - 65.0) - y.max(peak - 65.0)).abs()).sum::<f32>();
        out[t].change = (change / 24.0).min(12.0);
        let x = &mut out[t].values;
        let floor = real::powf(10.0, (noise - x[0]) * 0.1).min(1.0);
        let share = 1.0 / (1.0 + real::powf(10.0, -0.1 * x[1]));
        x[1] = db((share - 0.61 * floor).max(0.04 * share)) - db((1.0 - share - 0.39 * floor).max(0.01));
        // Above this contrast the hiss band is effectively absent. Keep a
        // clean tone from costing more than silence, even on a narrow recording.
        x[1] = x[1].max(-36.0);
        x[0] = (x[0] + db((1.0 - floor).max(0.05)) - peak).max(-50.0);
    }
    out
}
