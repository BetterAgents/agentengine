//! Overlap-save in two sizes. The first 8192 samples leave two whole long blocks
//! before the rest is heard. Gather for one, do the work during the next.
use crate::{Bounce, Frame, Listener, Response, respond::SECONDS};
use agentengine_core::{Vec3, math::real};
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};

const BLOCK: usize = 512;
const LONG: usize = 8 * BLOCK;
const HEAD: usize = 2 * LONG;
const SMALL: usize = BLOCK + 1;
const BIG: usize = LONG + 1;

// The real transform of 2B samples has B+1 bins. Separate arrays make the
// products of whole spectra vectorizable, with no shuffling of real and imaginary.
#[derive(Clone, PartialEq)]
struct Bins<const N: usize> {
    re: [f32; N],
    im: [f32; N],
}

impl<const N: usize> Bins<N> {
    const ZERO: Self = Self { re: [0.; N], im: [0.; N] };

    fn set(&mut self, bins: &[Complex32]) {
        for (i, bin) in bins.iter().enumerate() {
            self.re[i] = bin.re;
            self.im[i] = bin.im;
        }
    }

    #[inline]
    fn add_product(&mut self, x: &Self, h: &Self) {
        for i in 0..N {
            self.re[i] += x.re[i] * h.re[i] - x.im[i] * h.im[i];
            self.im[i] += x.re[i] * h.im[i] + x.im[i] * h.re[i];
        }
    }
}

struct Plans {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
}

/// Both plans and all the space they can ask for. Only the length can make a
/// transform fail, and is fixed by the type throughout.
struct Transform<const N: usize> {
    plans: &'static Plans,
    samples: Vec<f32>,
    bins: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl<const N: usize> Transform<N> {
    fn new() -> Self {
        static SHORT: OnceLock<Plans> = OnceLock::new();
        static LONG: OnceLock<Plans> = OnceLock::new();
        let cache = if N == SMALL { &SHORT } else { &LONG };
        let plans = cache.get_or_init(|| {
            let mut planner = RealFftPlanner::new();
            let size = 2 * (N - 1);
            Plans { forward: planner.plan_fft_forward(size), inverse: planner.plan_fft_inverse(size) }
        });
        let scratch_len = plans.forward.get_scratch_len().max(plans.inverse.get_scratch_len());
        Self {
            plans,
            samples: plans.forward.make_input_vec(),
            bins: plans.forward.make_output_vec(),
            scratch: vec![Complex32::default(); scratch_len],
        }
    }

    fn analyze(&mut self, dest: &mut Bins<N>) {
        self.plans
            .forward
            .process_with_scratch(&mut self.samples, &mut self.bins, &mut self.scratch)
            .expect("buffers made by this plan");
        dest.set(&self.bins);
    }

    fn synthesize(&mut self, src: &Bins<N>, out: &mut [f32]) {
        for (i, bin) in self.bins.iter_mut().enumerate() {
            *bin = Complex32::new(src.re[i], src.im[i]);
        }
        self.bins[0].im = 0.;
        self.bins[N - 1].im = 0.;
        self.plans
            .inverse
            .process_with_scratch(&mut self.bins, &mut self.samples, &mut self.scratch)
            .expect("buffers made by this plan and real DC and Nyquist bins");
        out.copy_from_slice(&self.samples[N - 1..]);
    }

    fn impulse(&mut self, samples: impl ExactSizeIterator<Item = f32>, dest: &mut Bins<N>) {
        // realfft does not normalize the inverse. Pay for that just once.
        let scale = 1. / self.samples.len() as f32;
        self.samples[samples.len()..].fill(0.);
        for (sample, x) in self.samples.iter_mut().zip(samples) {
            *sample = x * scale;
        }
        self.analyze(dest);
    }

    fn filter(&mut self, frames: &[Frame], out: &mut [Bins<N>; 2]) {
        for (ear, dest) in out.iter_mut().enumerate() {
            self.impulse(frames.iter().map(|frame| frame[ear]), dest);
        }
    }

    fn filters(&mut self, frames: &[Frame]) -> Box<[[Bins<N>; 2]]> {
        let mut filters = vec![[Bins::ZERO, Bins::ZERO]; frames.len().div_ceil(N - 1)];
        for (part, dest) in frames.chunks(N - 1).zip(&mut filters) {
            self.filter(part, dest);
        }
        filters.into()
    }
}

#[derive(PartialEq)]
struct Direction {
    from: Vec3,
    parts: Box<[Bins<SMALL>]>,
}

/// Immutable. Two slots can play the same response with independent histories.
#[derive(PartialEq)]
pub(super) struct Parts {
    head: Box<[[Bins<SMALL>; 2]]>,
    tail: Box<[[Bins<BIG>; 2]]>,
    directions: Vec<Direction>,
    // Two seconds can fall inside a partition. The shorter version shares all
    // preceding parts and substitutes just this last, zero-padded one.
    cut: Option<Box<[Bins<BIG>; 2]>>,
}

impl Parts {
    pub fn new(frames: &[Frame], rate: u32) -> Self {
        let (head, tail) = frames.split_at(HEAD.min(frames.len()));
        let quiet = |frames: &[Frame]| frames.iter().all(|&f| f == [0.; 2]);
        let head = if quiet(head) { Box::default() } else { Transform::new().filters(head) };
        let directions = Vec::new();
        if quiet(tail) {
            return Self { head, tail: Box::default(), directions, cut: None };
        }
        let mut transform = Transform::new();
        let limit = 2 * rate as usize - HEAD;
        let cut = (tail.len() > limit && !limit.is_multiple_of(LONG)).then(|| {
            let mut cut = Box::new([Bins::ZERO, Bins::ZERO]);
            transform.filter(&tail[limit / LONG * LONG..limit], &mut cut);
            cut
        });
        Self { head, tail: transform.filters(tail), directions, cut }
    }

    // The first 200 ms of a scene have four world directions. Each active
    // one uses at most 19 short parts and shares the forward transform.
    pub fn direction(&mut self, from: Vec3, samples: &[f32]) {
        let Some(end) = samples.iter().rposition(|&x| x != 0.) else { return };
        let mut transform = Transform::new();
        let mut parts = vec![Bins::ZERO; end / BLOCK + 1];
        for (chunk, dest) in samples[..=end].chunks(BLOCK).zip(&mut parts) {
            transform.impulse(chunk.iter().copied(), dest);
        }
        self.directions.push(Direction { from, parts: parts.into() });
    }
}

/// A ring of input spectra. One forward transform feeds both ears of every filter.
struct Level<const N: usize> {
    transform: Transform<N>,
    previous: Vec<f32>,
    history: Box<[Bins<N>]>,
    newest: usize,
}

type Sum<const N: usize> = Box<[Bins<N>; 2]>;

impl<const N: usize> Level<N> {
    fn new(count: usize) -> Self {
        Self {
            transform: Transform::new(),
            previous: vec![0.; N - 1],
            history: vec![Bins::ZERO; count].into(),
            newest: 0,
        }
    }

    fn push(&mut self, input: &[f32]) {
        let (before, now) = self.transform.samples.split_at_mut(N - 1);
        before.copy_from_slice(&self.previous);
        now.copy_from_slice(input);
        self.previous.copy_from_slice(input);
        self.newest = self.newest.checked_sub(1).unwrap_or(self.history.len() - 1);
        self.transform.analyze(&mut self.history[self.newest]);
    }

    /// The input spectrum of `k` blocks ago.
    fn ago(&self, k: usize) -> &Bins<N> {
        &self.history[(self.newest + k) % self.history.len()]
    }
}

fn clear<const N: usize>(sum: &mut [Bins<N>; 2]) {
    for ear in sum {
        ear.re.fill(0.);
        ear.im.fill(0.);
    }
}

/// The wet level of a response. A change spreads over one short block.
#[derive(Clone, Copy)]
struct Gain {
    value: f32,
    target: f32,
    step: f32,
    left: usize,
}

impl Gain {
    fn new(value: f32) -> Self {
        Self { value, target: value, step: 0., left: 0 }
    }

    fn to(&mut self, target: f32) {
        self.target = target;
        self.step = (target - self.value) / BLOCK as f32;
        self.left = BLOCK;
    }

    #[inline]
    fn next(&mut self) -> f32 {
        let value = self.value;
        if self.left > 0 {
            self.left -= 1;
            self.value = if self.left == 0 { self.target } else { value + self.step };
        }
        value
    }
}

/// How far the late part is on its way from one response to the next.
#[derive(Clone, Copy, PartialEq)]
enum Handover {
    Done,
    /// The old response still answers. A sum begun halfway cannot be used.
    Waiting,
    /// Both answer to the same input. The next long block fades between them,
    /// and with it begins the time of the new response.
    Both,
}

struct Tail {
    level: Level<BIG>,
    step: usize,
    gather: Vec<f32>,
    ready: [Vec<f32>; 2],
    next: [Vec<f32>; 2],
    sum: Sum<BIG>,
    joining: Sum<BIG>,
    /// The end of the old response, at its own level. It plays while `leaves`.
    leaving: [Vec<f32>; 2],
    leaves: bool,
    /// The level of the response that made `ready`.
    gain: Gain,
    playing: [Vec<f32>; 2],
    handover: Handover,
}

impl Tail {
    fn new(rate: u32, level: f32) -> Self {
        Self {
            // Enough for the longest response, so that any other can take over.
            level: Level::new((SECONDS * rate as usize - HEAD).div_ceil(LONG)),
            step: 0,
            gather: vec![0.; LONG],
            ready: std::array::from_fn(|_| vec![0.; LONG]),
            next: std::array::from_fn(|_| vec![0.; LONG]),
            sum: Box::new([Bins::ZERO, Bins::ZERO]),
            joining: Box::new([Bins::ZERO, Bins::ZERO]),
            leaving: std::array::from_fn(|_| vec![0.; LONG]),
            leaves: false,
            gain: Gain::new(level),
            playing: std::array::from_fn(|_| vec![0.; BLOCK]),
            handover: Handover::Done,
        }
    }

    /// `old` is there as long as a slot fades or the handover needs it.
    fn advance(&mut self, answer: &Answer, old: Option<&Answer>, input: &[f32]) {
        let step = self.step;
        if step == 0 {
            std::mem::swap(&mut self.ready, &mut self.next);
            self.level.push(&self.gather);
            clear(&mut self.sum);
            clear(&mut self.joining);
            self.leaves = self.handover == Handover::Both;
            if self.leaves {
                self.gain = answer.gain;
            }
            self.handover = match self.handover {
                Handover::Waiting => Handover::Both,
                Handover::Both | Handover::Done => Handover::Done,
            };
        }
        let (response, old) = (&answer.response, old.map(|old| &old.response));
        let (sounding, joining) = match (self.handover, old) {
            (Handover::Done, _) | (_, None) => (response, None),
            (Handover::Waiting, Some(old)) => (old, None),
            (Handover::Both, Some(old)) => (old, Some(response)),
        };
        match step {
            0 => {}
            1..=5 => {
                add_late(&self.level, sounding, step, &mut self.sum);
                if let Some(joining) = joining {
                    add_late(&self.level, joining, step, &mut self.joining);
                }
            }
            _ => {
                let ear = step - 6;
                let next = &mut self.next[ear];
                read_late(&mut self.level, sounding, &self.sum[ear], next);
                if let Some(joining) = joining {
                    let leaving = &mut self.leaving[ear];
                    std::mem::swap(leaving, next);
                    read_late(&mut self.level, joining, &self.joining[ear], next);
                    // A level takes one short block, so by then it is at its end.
                    let level = self.gain.target;
                    for (i, (new, old)) in next.iter_mut().zip(leaving).enumerate() {
                        let part = i as f32 / LONG as f32;
                        *new *= part;
                        *old *= level * (1. - part);
                    }
                }
            }
        }
        self.gather[step * BLOCK..][..BLOCK].copy_from_slice(input);
        self.step = (step + 1) % 8;
    }

    /// The late part for these samples of the short block, at the level of
    /// whichever response made it. Every answer adds the same.
    fn play(&mut self, block: Range<usize>) {
        let start = (self.step + 7) % 8 * BLOCK;
        for i in block {
            let gain = self.gain.next();
            for ear in 0..2 {
                let leaving = if self.leaves { self.leaving[ear][start + i] } else { 0. };
                self.playing[ear][i] = self.ready[ear][start + i] * gain + leaving;
            }
        }
    }
}

/// How many long parts this response plays. A load limit can leave some out.
fn late_parts(response: &Response) -> usize {
    response.parts.tail.len().min(response.frames.saturating_sub(HEAD).div_ceil(LONG))
}

fn add_late(level: &Level<BIG>, response: &Response, step: usize, sum: &mut [Bins<BIG>; 2]) {
    let count = late_parts(response);
    let cut = if response.limited() { response.parts.cut.as_deref() } else { None };
    for k in count * (step - 1) / 5..count * step / 5 {
        let h = cut.filter(|_| k + 1 == count).unwrap_or(&response.parts.tail[k]);
        for (sum, h) in sum.iter_mut().zip(h) {
            sum.add_product(level.ago(k), h);
        }
    }
}

fn read_late(level: &mut Level<BIG>, response: &Response, sum: &Bins<BIG>, out: &mut [f32]) {
    if late_parts(response) == 0 {
        out.fill(0.);
    } else {
        level.transform.synthesize(sum, out);
    }
}

/// A change of bearing spreads over one short block, even if the device splits it.
struct Pan {
    from: Vec3,
    gain: Frame,
    target: Frame,
    step: Frame,
    left: usize,
}

impl Pan {
    fn new(from: Vec3) -> Self {
        Self { from, gain: [1.; 2], target: [1.; 2], step: [0.; 2], left: 0 }
    }

    fn turn(&mut self, right: Vec3, first: bool) {
        let side = (self.from.dot(right) as f32).clamp(-1., 1.);
        let target = [(1. - side).sqrt(), (1. + side).sqrt()];
        if first {
            self.gain = target;
            self.left = 0;
        } else if self.target != target {
            self.step = std::array::from_fn(|i| (target[i] - self.gain[i]) / BLOCK as f32);
            self.left = BLOCK;
        }
        self.target = target;
    }

    #[inline]
    fn next(&mut self) -> Frame {
        let gain = self.gain;
        if self.left > 0 {
            self.left -= 1;
            self.gain[0] += self.step[0];
            self.gain[1] += self.step[1];
            if self.left == 0 {
                self.gain = self.target;
            }
        }
        gain
    }
}

struct Tap {
    delay: usize,
    weight: [f32; 4],
    pan: Pan,
}

impl Tap {
    fn mix(&mut self, input: &[[f32; 4]], out: &mut [Frame]) {
        let [a, b, c, d] = self.weight;
        let add = |wet: &mut Frame, x: &[f32; 4], [l, r]: Frame| {
            let level = x[0] * a + x[1] * b + x[2] * c + x[3] * d;
            wet[0] += level * l;
            wet[1] += level * r;
        };
        if self.pan.left == 0 {
            for (wet, x) in out.iter_mut().zip(input) {
                add(wet, x, self.pan.gain);
            }
        } else {
            for (wet, x) in out.iter_mut().zip(input) {
                add(wet, x, self.pan.next());
            }
        }
    }
}

impl Tap {
    fn new(bounce: &Bounce, rate: u32) -> Self {
        // The four bands are low, the differences of adjacent lows, and
        // the remainder. Equal gains therefore give exactly the input.
        let [a, b, c, d] = bounce.gain;
        Self {
            delay: (bounce.delay * rate as f32).round() as usize,
            weight: [a - b, b - c, c - d, d].map(|v| v * std::f32::consts::FRAC_1_SQRT_2),
            pan: Pan::new(bounce.from),
        }
    }
}

/// The input in the four bands of the early taps.
struct Banded {
    ring: Vec<[f32; 4]>,
    at: usize,
    low: [f32; 3],
    poles: [f32; 3],
}

impl Banded {
    fn new(rate: u32) -> Self {
        // Room for a whole new block without overwriting the oldest tap of 0.2 s.
        let size = (rate as usize).div_ceil(5) + BLOCK;
        let poles = [250., 1000., 4000.].map(|hz| 1. - real::expf(-std::f32::consts::TAU * hz / rate as f32));
        Self { ring: vec![[0.; 4]; size.next_power_of_two()], at: 0, low: [0.; 3], poles }
    }

    fn write(&mut self, input: &[f32]) {
        let mask = self.ring.len() - 1;
        for &x in input {
            for (low, pole) in self.low.iter_mut().zip(self.poles) {
                *low += pole * (x - *low);
                if low.is_subnormal() {
                    *low = 0.;
                }
            }
            self.ring[self.at] = [self.low[0], self.low[1], self.low[2], x];
            self.at = (self.at + 1) & mask;
        }
    }

    /// Mix the taps for the samples written last, as many as `out` holds.
    fn mix(&self, taps: &mut [Tap], out: &mut [Frame]) {
        let mask = self.ring.len() - 1;
        for tap in taps {
            // Mix a run of consecutive samples from each tap. Only a wrap
            // around the ring breaks that run in two.
            let start = self.at.wrapping_sub(out.len() + tap.delay) & mask;
            let n = out.len().min(self.ring.len() - start);
            tap.mix(&self.ring[start..start + n], &mut out[..n]);
            if n < out.len() {
                tap.mix(&self.ring[..out.len() - n], &mut out[n..]);
            }
        }
    }
}

// Leave headroom for the unnormalized FFT and the sums. A broken send must
// not poison every partition for the next six seconds.
fn clean(x: f32) -> f32 {
    if x.abs() < 1e20 { x } else { 0. }
}

/// Everything that a slot has heard, on its way through the converter and
/// in the histories. It does not depend on the response, only on its rate.
/// So another response can take it over and answer to the same past.
struct Past {
    head: Level<SMALL>,
    sum: Sum<SMALL>,
    tail: Tail,
    banded: Banded,
    input: Vec<f32>,
    used: usize,
    begun: bool,
    rate: u32,
    device: u32,
    phase: u32,
    delay: f32,
    bridge: usize,
    partial: f32,
    at: usize,
    pending: [f32; HISTORY],
}

/// One response with its own direction, loudness and last output.
struct Answer {
    response: Response,
    wet: [Vec<f32>; 2],
    taps: Vec<Tap>,
    directions: Vec<(Pan, Vec<f32>)>,
    pan: Pan,
    right: Vec3,
    first: bool,
    output: Box<[Frame; HISTORY]>,
    gain: Gain,
}

/// An answer and where it goes. The first one stays, a second one leaves.
struct Voice<'a> {
    answer: &'a mut Answer,
    out: &'a mut [Frame],
}

impl Answer {
    fn new(response: &Response) -> Self {
        let directions = &response.parts.directions;
        Self {
            response: response.clone(),
            wet: std::array::from_fn(|_| vec![0.; BLOCK]),
            taps: response.early.iter().map(|bounce| Tap::new(bounce, response.rate)).collect(),
            directions: directions.iter().map(|d| (Pan::new(d.from), vec![0.; BLOCK])).collect(),
            pan: Pan::new(response.from),
            right: Vec3::ZERO,
            first: true,
            output: Box::new([[0.; 2]; HISTORY]),
            gain: Gain::new(response.level),
        }
    }

    fn turn(&mut self, right: Vec3) {
        if right == self.right || !right.is_finite() {
            return;
        }
        self.right = right;
        self.pan.turn(right, self.first);
        for tap in &mut self.taps {
            tap.pan.turn(right, self.first);
        }
        for (pan, _) in &mut self.directions {
            pan.turn(right, self.first);
        }
    }

    /// Answer to the last whole block. This plays while the next one is collected.
    fn prepare(&mut self, past: &mut Past) {
        let parts = &self.response.parts;
        let Past { head, sum, .. } = past;
        if parts.head.is_empty() {
            self.wet[0].fill(0.);
            self.wet[1].fill(0.);
        } else {
            clear(sum);
            for (k, h) in parts.head.iter().enumerate() {
                sum[0].add_product(head.ago(k), &h[0]);
                sum[1].add_product(head.ago(k), &h[1]);
            }
            for (ear, out) in sum.iter().zip(&mut self.wet) {
                head.transform.synthesize(ear, out);
            }
        }
        for (direction, (_, out)) in parts.directions.iter().zip(&mut self.directions) {
            clear(sum);
            for (k, h) in direction.parts.iter().enumerate() {
                sum[0].add_product(head.ago(k), h);
            }
            head.transform.synthesize(&sum[0], out);
        }
    }

    /// Play as many samples as `past` has just heard.
    #[inline]
    fn play(&mut self, past: &Past, out: &mut [Frame]) {
        self.first = false;
        out.fill([0.; 2]);
        past.banded.mix(&mut self.taps, out);
        let block = past.used - out.len()..past.used;
        let late = &past.tail.playing;
        for (y, i) in out.iter_mut().zip(block) {
            for (pan, signal) in &mut self.directions {
                let [l, r] = pan.next();
                y[0] += signal[i] * l;
                y[1] += signal[i] * r;
            }
            let (pan, gain) = (self.pan.next(), self.gain.next());
            for ear in 0..2 {
                y[ear] = (y[ear] + self.wet[ear][i] * pan[ear]) * gain + late[ear][i] * pan[ear];
            }
        }
    }
}

// Eight zero crossings on either side, widened at lower device rates. Both
// rings are on the response clock. At most 48/8 = 6 response samples per
// device frame, plus one fractional frame and 2 * 8 * 6 filter samples.
const RADIUS: f32 = 8.;
const PHASES: f32 = 2048.;
const HISTORY: usize = 128;
const BRIDGE: usize = 64;
type Window = &'static [f32];

fn window() -> Window {
    static WEIGHTS: OnceLock<Vec<f32>> = OnceLock::new();
    WEIGHTS.get_or_init(|| {
        (0..=(RADIUS * PHASES) as usize)
            .map(|i| {
                if i == 0 {
                    return 1.;
                }
                let x = i as f32 * std::f32::consts::PI / PHASES;
                real::sinf(x) / x * (0.5 + 0.5 * real::cosf(x / RADIUS))
            })
            .collect()
    })
}

#[inline]
fn weights(window: Window, scale: f32, at: f32, mut use_weight: impl FnMut(i32, f32)) {
    // At an exact sample time the other sinc weights are all zero. This
    // keeps both filters to one tap when the clocks line up again.
    if scale == 1. && at.fract() == 0. {
        use_weight(at as i32, 1.);
        return;
    }
    let radius = RADIUS / scale;
    for i in (at - radius).ceil() as i32..=(at + radius).floor() as i32 {
        let phase = ((at - i as f32).abs() * scale * PHASES).round() as usize;
        use_weight(i, window[phase.min(window.len() - 1)]);
    }
}

#[inline]
fn interpolate(window: Window, scale: f32, at: f32, source: impl Fn(i32) -> Frame) -> Frame {
    let mut sum = [0.; 2];
    weights(window, scale, at, |i, weight| {
        let sample = source(i);
        sum[0] += sample[0] * weight;
        sum[1] += sample[1] * weight;
    });
    sum.map(|x| x * scale)
}

/// Keep recordings made above the processing limit to six seconds at 48 kHz.
pub(super) fn downsample(samples: &[Frame], rate: u32, peak: f32) -> Vec<Frame> {
    let window = window();
    let scale = 48000. / rate as f32;
    let length = |n: usize| (n as u64 * 48000).div_ceil(u64::from(rate)) as usize;
    let end = samples.iter().rposition(|[l, r]| l.abs().max(r.abs()) > peak * 1e-5).map_or(0, |i| i + 1);
    // Keep both lobes, even for a pulse at sample zero. At six seconds
    // shorten the padding first, preserving the final return in either ear.
    let limit = 6 * 48000;
    let delay = (RADIUS as usize).min(limit - length(end));
    let count = (length(samples.len()) + delay + RADIUS as usize).min(limit);
    let mut out: Vec<_> = (0..count)
        .map(|i| {
            let pos = (i as i64 - delay as i64) * i64::from(rate);
            let start = pos.div_euclid(48000) as i32;
            interpolate(window, scale, pos.rem_euclid(48000) as f32 / 48000., |j| {
                samples.get((start + j) as usize).copied().unwrap_or_default().map(|x| x / peak)
            })
        })
        .collect();
    // On an exact sample boundary some or all of the leading lobe can be zero.
    // Trim that silence once for both ears, just as for an unconverted recording.
    let peak = out.iter().flatten().map(|s| s.abs()).fold(0., f32::max);
    let silent = out.iter().take(delay).take_while(|frame| frame[0].abs().max(frame[1].abs()) <= peak * 1e-5).count();
    out.drain(..silent);
    // Trimming padding alone must not shorten a six-second recording.
    out.resize(out.len().max(length(samples.len())), [0.; 2]);
    out
}

impl Past {
    fn new(rate: u32, level: f32) -> Self {
        Self {
            // The early directions of a scene last longer than its head.
            head: Level::new((rate as usize).div_ceil(5).max(HEAD).div_ceil(BLOCK)),
            sum: Box::new([Bins::ZERO, Bins::ZERO]),
            tail: Tail::new(rate, level),
            banded: Banded::new(rate),
            input: vec![0.; BLOCK],
            used: 0,
            begun: false,
            rate,
            device: rate,
            phase: 0,
            delay: 0.,
            bridge: 0,
            partial: 0.,
            at: 0,
            pending: [0.; HISTORY],
        }
    }

    fn set_device(&mut self, rate: u32) {
        let device = rate.clamp(8000, 192000);
        if self.device != device {
            // Only the denominator of the fractional response frame changes.
            self.phase = (u64::from(self.phase) * u64::from(device) / u64::from(self.device)) as u32;
            self.device = device;
        }
    }

    /// Take clean input at the rate of the response, at most to the end of the block.
    fn hear(&mut self, input: &[f32]) {
        self.begun = true;
        self.banded.write(input);
        self.input[self.used..][..input.len()].copy_from_slice(input);
        self.tail.play(self.used..self.used + input.len());
        self.used += input.len();
    }

    /// Once a block is full, let every answer prepare the next one.
    fn advance(&mut self, voices: &mut [Voice]) {
        if self.used < BLOCK {
            return;
        }
        self.used = 0;
        self.head.push(&self.input);
        let old = voices.get(1).map(|voice| &*voice.answer);
        self.tail.advance(voices[0].answer, old, &self.input);
        for voice in voices {
            voice.answer.prepare(self);
        }
    }

    fn direct_share(&self) -> f32 {
        self.bridge.min(BRIDGE) as f32 / BRIDGE as f32
    }

    fn bridge_output(&self, output: &[Frame; HISTORY], first: usize, out: &mut Frame) {
        // Average all the ticks in this device frame. With no tick,
        // hold the last completed frame instead.
        let count = (self.at.wrapping_sub(first) % HISTORY).max(1);
        let mut direct = output[self.at];
        for i in 1..count {
            let earlier = output[self.at.wrapping_sub(i) % HISTORY];
            direct[0] += earlier[0];
            direct[1] += earlier[1];
        }
        let share = self.direct_share();
        for (sample, sum) in out.iter_mut().zip(direct) {
            *sample = *sample * (1. - share) + sum * (share / count as f32);
        }
    }

    /// Each voice gets as many frames as there are samples.
    fn process(&mut self, input: &[f32], voices: &mut [Voice]) {
        if input.is_empty() {
            return;
        }
        let rate = self.rate;
        // Once conversion has started, even a switch back to the native rate
        // must play the samples still in flight on both sides of the FFT.
        if rate == self.device && self.delay == 0. {
            let mut done = 0;
            let mut heard = [0.; BLOCK];
            while done < input.len() {
                let n = (BLOCK - self.used).min(input.len() - done);
                for (y, &x) in heard.iter_mut().zip(&input[done..done + n]) {
                    *y = clean(x);
                }
                self.hear(&heard[..n]);
                for voice in voices.iter_mut() {
                    voice.answer.play(self, &mut voice.out[done..done + n]);
                }
                self.advance(voices);
                done += n;
            }
            for voice in voices {
                // A faster device may ask for output before the next tick.
                voice.answer.output[self.at] = voice.out[done - 1];
            }
            return;
        }
        // An integer remainder keeps the two clocks together across any split.
        let window = window();
        let step = rate as f32 / self.device as f32;
        let bandwidth = (self.device as f32 / rate as f32).min(1.);
        let radius = RADIUS / bandwidth;
        if self.delay == 0. {
            self.delay = radius;
            if self.begun {
                // Keep the undelayed path until both filters are full, then
                // fade to their answers. Replaying a whole filter of past
                // samples here would repeat attacks and jump back in phase.
                self.bridge = (2. * radius).ceil() as usize + BRIDGE;
            }
        }
        for (frame, &x) in input.iter().enumerate() {
            // Move the centre gradually after a change of bandwidth. An
            // instant change could skip or replay a whole stretch of sound.
            self.delay += (radius - self.delay).clamp(-step / 64., step / 64.);
            self.phase += rate;
            // Deposit this input's contributions now, at the rate at which
            // it arrived. They survive even a switch before the next tick.
            let centre = self.delay + self.phase as f32 / self.device as f32;
            let x = clean(x);
            let value = x * step.min(1.);
            weights(window, bandwidth, centre, |i, w| {
                if i > 0 {
                    self.pending[(self.at + i as usize) % HISTORY] += w * value;
                }
            });
            let mut left = step;
            let first = self.at;
            while self.phase >= self.device {
                self.phase -= self.device;
                self.at = (self.at + 1) % HISTORY;
                let mut sample = std::mem::take(&mut self.pending[self.at]);
                if self.bridge > 0 {
                    // Sum the sends by their share of this response frame.
                    // A whole send may fit between two response ticks.
                    let rest = self.phase as f32 / self.device as f32;
                    let direct = std::mem::take(&mut self.partial) + x * (left - rest);
                    left = rest;
                    let share = self.direct_share();
                    sample = sample * (1. - share) + direct * share;
                    self.bridge -= 1;
                }
                self.hear(&[clean(sample)]);
                for voice in voices.iter_mut() {
                    let mut wet = [[0.; 2]];
                    voice.answer.play(self, &mut wet);
                    voice.answer.output[self.at] = wet[0];
                }
                self.advance(voices);
            }
            let ago = self.delay - self.phase as f32 / self.device as f32;
            if self.bridge > 0 {
                self.partial += x * left;
            }
            for voice in voices.iter_mut() {
                let output = &voice.answer.output;
                let y = &mut voice.out[frame];
                *y = interpolate(window, bandwidth, ago, |i| {
                    if i < 0 { [0.; 2] } else { output[self.at.wrapping_sub(i as usize) % HISTORY] }
                });
                if self.bridge > 0 {
                    self.bridge_output(output, first, y);
                }
            }
        }
    }
}

pub(crate) struct Convolver {
    past: Box<Past>,
    answer: Answer,
}

impl Convolver {
    pub fn new(response: &Response, rate: u32) -> Self {
        // The callback never makes the table of the converter.
        window();
        let mut this = Self { past: Box::new(Past::new(response.rate, response.level)), answer: Answer::new(response) };
        this.listen(Listener::default(), rate);
        this
    }

    pub fn listen(&mut self, listener: Listener, rate: u32) {
        self.answer.turn(listener.basis.x());
        self.past.set_device(rate);
    }

    pub fn set_level(&mut self, level: f32) {
        self.answer.gain.to(level);
        // Until a handover ends, the late part belongs to the response before.
        if !self.needs_old() {
            self.past.tail.gain.to(level);
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut [Frame]) {
        self.past.process(input, &mut [Voice { answer: &mut self.answer, out }]);
    }

    /// Answer from now on to all that `old` has heard. It gets an empty past in return,
    /// so play it only through [`Self::process_with`]. False when the two run at
    /// different rates, and then nothing changes. Moves pointers and one short block of work.
    pub fn follow(&mut self, old: &mut Self) -> bool {
        if self.past.rate != old.past.rate {
            return false;
        }
        std::mem::swap(&mut self.past, &mut old.past);
        // The converter still reads a few frames from before.
        self.answer.output.copy_from_slice(&*old.answer.output);
        let late = [&self.answer, &old.answer].iter().any(|answer| late_parts(&answer.response) > 0);
        self.past.tail.handover = if late { Handover::Waiting } else { Handover::Done };
        self.answer.prepare(&mut self.past);
        true
    }

    /// Play this response and the one it follows from one history.
    pub fn process_with(&mut self, old: &mut Self, input: &[f32], out: &mut [Frame], old_out: &mut [Frame]) {
        let new = Voice { answer: &mut self.answer, out };
        self.past.process(input, &mut [new, Voice { answer: &mut old.answer, out: old_out }]);
    }

    /// Whether the late part still comes from the response before.
    pub fn needs_old(&self) -> bool {
        self.past.tail.handover != Handover::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Energy, Place, respond::Unit, reverb::tests::energy};

    fn render(response: &Response, input: &[f32], rate: u32, split: usize) -> Vec<Frame> {
        let mut conv = Convolver::new(response, rate);
        let mut output = vec![[f32::NAN; 2]; input.len()];
        for (x, y) in input.chunks(split).zip(output.chunks_mut(split)) {
            conv.process(x, y);
        }
        output
    }

    #[test]
    fn continuous_input_agrees_with_direct_convolution_at_partition_edges_and_after_wrap() {
        let times = [0, 1, 511, 512, 513, 4095, 8191, 8192, 8193, 12287, 12288, 17003, 32000, 47540];
        let mut ir = vec![[0.; 2]; 47541];
        for (i, time) in times.into_iter().enumerate() {
            ir[time] = [(i as f32 - 6.) * 0.07, if i % 2 == 0 { 0.2 } else { -0.3 }];
        }
        let mut seed = 159u32;
        let x: Vec<_> = (0..150000)
            .map(|_| {
                seed = seed.wrapping_mul(48271).wrapping_add(7);
                (seed >> 8) as f32 / 8388608. - 1.
            })
            .collect();
        let response = Response::from_samples(&ir, 48000).unwrap();
        let out = render(&response, &x, 48000, 1801);
        assert_eq!(out, render(&response, &x, 48000, 7));
        let norm = 0.5 / energy(&ir).sqrt();
        let mut error = 0.;
        for (i, frame) in out.iter().enumerate() {
            for (ear, &value) in frame.iter().enumerate() {
                let reference = times.iter().filter_map(|&t| {
                    let sample = i.checked_sub(t + BLOCK)?;
                    Some(f64::from(x[sample]) * f64::from(ir[t][ear]))
                });
                error += (f64::from(value) - norm * reference.sum::<f64>()).powi(2);
            }
        }
        let db = 10. * (error / energy(&out)).log10();
        eprintln!("continuous stereo error against direct convolution {db:.1} dB");
        assert!(db < -100.);
    }

    #[test]
    fn each_tail_phase_does_only_its_share_even_at_ring_wrap() {
        let counted = |seconds| {
            let mut ir = vec![[0.; 2]; seconds * 48000];
            ir[0] = [1.; 2];
            let mut response = Response::from_samples(&ir, 48000).unwrap();
            for part in ir[HEAD..].chunks_mut(LONG) {
                part[0] = [1.; 2];
            }
            response.parts = Arc::new(Parts::new(&ir, 48000));
            response
        };
        // Alone, and while one response takes over from another.
        for (seconds, from) in [(2, None), (6, None), (6, Some(2)), (2, Some(6)), (6, Some(6))] {
            let (response, old) = (counted(seconds), from.map(counted));
            let (answer, old) = (Answer::new(&response), old.as_ref().map(Answer::new));
            let mut tail = Tail::new(48000, 1.);
            // Each unit of DC in the running total counts exactly one
            // partition. The first push wraps newest from zero to the end.
            for x in &mut tail.level.history {
                x.re[0] = 1.;
            }
            tail.gather[0] = 1.;
            if old.is_some() {
                tail.handover = Handover::Waiting;
            }
            for phase in 0..8 {
                tail.advance(&answer, old.as_ref(), &[0.; BLOCK]);
                assert_eq!(tail.level.newest, tail.level.history.len() - 1);
                let share = |seconds: usize| (phase.min(5) * (seconds * 48000 - HEAD).div_ceil(LONG) / 5) as f32;
                let summed = |sum: &Sum<BIG>, ear: usize| sum[ear].re[0] * (2 * LONG) as f32;
                for ear in 0..2 {
                    assert_eq!(summed(&tail.sum, ear), share(from.unwrap_or(seconds)), "{seconds} s, phase {phase}");
                    assert_eq!(summed(&tail.joining, ear), from.map_or(0., |_| share(seconds)), "{from:?}, {phase}");
                    // A new response fades in from nothing at the first frame.
                    assert_eq!(tail.next[ear][1] != 0., phase >= 6 + ear);
                }
                assert_eq!(tail.handover == Handover::Done, from.is_none());
            }
            tail.advance(&answer, old.as_ref(), &[0.; BLOCK]);
            assert!(tail.handover == Handover::Done && tail.leaves == from.is_some());
        }
    }

    #[test]
    fn the_silence_floor_is_shared_by_the_two_ears_at_the_limit() {
        let mut ir = vec![[0.; 2]; 576000];
        ir[..2].fill([1., 0.]);
        ir[480..482].fill([0., 1.]);
        let silence = 1e-5_f32;
        for tail in [1e-8, silence.next_down(), silence, silence.next_up()] {
            ir[575999][0] = tail;
            let out = downsample(&ir, 96000, 1.);
            assert_eq!(out.len(), 288000);
            if tail <= silence {
                let peak = out.iter().position(|pair| pair[0] > 0.8).unwrap();
                assert!(peak > 0 && out[peak - 1][0] < -0.09, "tail {tail}, peak {peak}");
                assert!(out[..240].iter().all(|pair| pair[1].abs() < 1e-6));
                for i in 0..24 {
                    assert!((out[i][0] - out[240 + i][1]).abs() < 1e-6, "{tail} at {i}");
                }
            } else {
                assert!(out[287999][0] > 0.);
            }
        }
    }

    #[test]
    fn downsampling_keeps_both_ends_of_six_seconds() {
        let mut ir = vec![[0.; 2]; 576000];
        ir[0][0] = 1.;
        ir[575998][1] = 1.;
        let out = downsample(&ir, 96000, 1.);
        assert_eq!(out.len(), 288000);
        assert_eq!(out[0][0], 0.5);
        assert_eq!(out[287999][1], 0.5);
    }

    #[test]
    fn changes_of_rate_preserve_timing_and_pitch() {
        for source in [44100, 48000, 96000] {
            let mut ir = vec![[0.; 2]; source / 4 + 1];
            ir[0][0] = 1.;
            ir[source / 4][1] = 1.;
            let response = Response::from_samples(&ir, source as u32).unwrap();
            assert_eq!(response.rate, source.min(48000) as u32);
            for device in [44100, 96000] {
                let mut input = vec![0.; device as usize / 3];
                input[111] = 1.;
                let out = render(&response, &input, device, 433);
                assert_eq!(out, render(&response, &input, device, 512));
                let peak = |ear: usize| {
                    out.iter().enumerate().max_by(|(_, a), (_, b)| a[ear].abs().total_cmp(&b[ear].abs())).unwrap().0
                };
                let (first, second) = (peak(0), peak(1));
                let delay = BLOCK as f32 / response.rate as f32;
                let extra = if device == response.rate { 0. } else { 2. * RADIUS / device.min(response.rate) as f32 };
                let expected = 111. + (delay + extra) * device as f32;
                assert!((first as f32 - expected).abs() < 2., "at {device} Hz, {first} instead of {expected}");
                assert!((second - first).abs_diff(device as usize / 4) <= 1);
                assert!(out[first][0].abs() > 0.07 && out[second][1].abs() > 0.07);

                let tone = |i| (i as f32 * 2000. * std::f32::consts::TAU / device as f32).sin();
                let input: Vec<_> = (0..device / 5).map(tone).collect();
                let wet = render(&response, &input, device, 97);
                let steady = &wet[device as usize / 10..];
                let cycles = steady.windows(2).filter(|p| p[0][0] <= 0. && p[1][0] > 0.).count();
                assert!(cycles.abs_diff(200) <= 1, "{source} Hz to {device} Hz, {cycles} cycles");
                let amplitude = (2. * energy(steady) / steady.len() as f64).sqrt();
                assert!((amplitude - 0.5 / 2f64.sqrt()).abs() < 0.01, "{amplitude}");
            }
        }
    }

    #[test]
    fn a_running_tail_keeps_its_time_when_the_device_changes() {
        let mut ir = vec![[0.; 2]; 24001];
        ir[0] = [1., 0.];
        ir[24000] = [0., 1.];
        let response = Response::from_samples(&ir, 48000).unwrap();
        let mut unit = Unit::new(&Place::Response(response), 48000);
        let mut first = vec![0.; 12000];
        first[0] = 1.;
        unit.process(&first, &mut vec![[0.; 2]; first.len()]);
        unit.listen(Listener::default(), 44100);
        unit.process(&[0.; 4410], &mut [[0.; 2]; 4410]);
        unit.listen(Listener::default(), 96000);
        let mut out = vec![[0.; 2]; 20000];
        unit.process(&[0.; 20000], &mut out);
        let at = out.iter().position(|y| y[1].abs() > 0.2).unwrap();
        assert!(at.abs_diff(2 * (7200 + BLOCK) + 16) <= 2, "arrival at {at}");
        assert!(out.iter().all(|y| y[0].abs() < 1e-5 && y[1].is_finite()));
    }

    fn switch_from_native(device: u32, send: impl Fn(i32) -> f32) -> Vec<Frame> {
        let response = Response::from_samples(&[[1., 0.]], 48000).unwrap();
        let mut unit = Convolver::new(&response, 48000);
        // Time is in half-native frames for the 48 to 96 kHz tests.
        // End on a short callback and change clocks at time zero.
        let input: Vec<_> = (-1028..=0).map(|i| send(i * 2)).collect();
        let mut before = vec![[0.; 2]; input.len()];
        for (x, y) in input.chunks(BLOCK).zip(before.chunks_mut(BLOCK)) {
            unit.process(x, y);
        }
        assert_eq!(unit.past.delay, 0.);
        assert!((before.last().unwrap()[0] - 0.5).abs() < 1e-5);
        unit.listen(Listener::default(), device);
        let input: Vec<_> = (1..=4 * (BLOCK + 64) as i32).map(send).collect();
        let mut out = vec![[0.; 2]; input.len()];
        for (x, y) in input.chunks(47).zip(out.chunks_mut(47)) {
            unit.process(x, y);
        }
        out
    }

    #[test]
    fn leaving_native_rate_keeps_a_steady_send_steady_on_both_sides_of_the_fft() {
        for rate in [96000, 44100, 8000, 192000] {
            let out = switch_from_native(rate, |_| 1.);
            // A hole in the output filter is heard immediately. One in
            // the input filter arrives about one block later.
            let error = out.iter().map(|frame| (frame[0] - 0.5).abs()).max_by(f32::total_cmp).unwrap();
            eprintln!("48 kHz to {rate} Hz, largest deviation from 0.5: {error:.7}");
            assert!(error < 0.001);
        }
    }

    #[test]
    fn leaving_native_rate_keeps_the_order_of_alternating_samples() {
        // At the old Nyquist frequency the new device has a zero between
        // each pair of opposite samples. Check every original sample time.
        let out = switch_from_native(96000, |i| [1., 0., -1., 0.][i.rem_euclid(4) as usize]);
        for (i, frame) in out.iter().skip(1).step_by(2).enumerate() {
            let sign = if i % 2 == 0 { -1. } else { 1. };
            // Each pair averages to ±0.5. The sinc at its cutoff gives
            // the same value. The change arrives after the FFT.
            let level = if i < BLOCK + RADIUS as usize { 0.5 } else { 0.25 };
            assert!((frame[0] - sign * level).abs() < 1e-5, "sample {i}: {frame:?}");
        }
    }

    #[test]
    fn leaving_native_rate_does_not_jump_back_half_a_wave() {
        // At 3 kHz, adding the eight-frame delay in one step would turn
        // a peak into a trough. Neither filter should add a larger step
        // than the original tone has at 48 kHz.
        let out = switch_from_native(96000, |i| (i as f32 * std::f32::consts::PI / 16.).cos());
        let mut previous = 0.5;
        for (i, [x, _]) in out.into_iter().enumerate() {
            assert!((x - previous).abs() < 0.2, "frame {i}: {previous} to {x}");
            previous = x;
        }
    }

    #[test]
    fn leaving_native_rate_does_not_repeat_the_last_impulse() {
        let response = Response::from_samples(&[[1., 0.]], 48000).unwrap();
        let mut unit = Convolver::new(&response, 48000);
        unit.process(&[1.], &mut [[0.; 2]]);
        unit.listen(Listener::default(), 96000);
        let mut out = [[0.; 2]; 2 * (BLOCK + 32)];
        unit.process(&[0.; 2 * (BLOCK + 32)], &mut out);
        for (i, frame) in out.iter().skip(1).step_by(2).enumerate() {
            let expected = if i + 1 == BLOCK + RADIUS as usize { 0.5 } else { 0. };
            assert!((frame[0] - expected).abs() < 1e-5, "sample {i}: {frame:?}");
        }
    }

    #[test]
    fn the_bridge_keeps_impulses_between_ticks_in_both_directions() {
        let response = Response::from_samples(&[[1., 0.]], 48000).unwrap();
        // The first send on the new device ends before a response tick.
        let mut unit = Convolver::new(&response, 48000);
        unit.process(&[0.], &mut [[0.; 2]]);
        unit.listen(Listener::default(), 96000);
        let mut input = [0.; 2 * (BLOCK + 32)];
        input[0] = 1.;
        let mut out = [[0.; 2]; 2 * (BLOCK + 32)];
        unit.process(&input[..1], &mut out[..1]);
        unit.process(&input[1..], &mut out[1..]);
        assert!((out[2 * (BLOCK + RADIUS as usize) + 1][0] - 0.25).abs() < 1e-5);

        // In the opposite direction the first wet sample lands between
        // device ticks. It must contribute to the first group of six.
        let mut unit = Convolver::new(&response, 48000);
        unit.process(&input[..BLOCK], &mut out[..BLOCK]);
        unit.listen(Listener::default(), 8000);
        unit.process(&[0.], &mut out[..1]);
        assert!((out[0][0] - 0.5 / 6.).abs() < 1e-5);
    }

    #[test]
    fn a_rate_switch_keeps_an_impulse_in_either_conversion_ring() {
        let response = Response::from_samples(&[[1., 0.]], 48000).unwrap();
        let mut input = [0.; 2 * (BLOCK + 48)];
        input[0] = 1.;
        let reference = render(&response, &input, 96000, 127);
        // First, switch after just one device frame, before the input has
        // reached the FFT. Then switch with the answer in the output filter.
        for at in [1, 2 * (BLOCK + 9)] {
            let mut unit = Convolver::new(&response, 96000);
            let mut before = vec![[0.; 2]; at];
            unit.process(&input[..at], &mut before);
            assert_eq!(before, reference[..at]);
            unit.listen(Listener::default(), 48000);
            let mut after = vec![[0.; 2]; (input.len() - at) / 2];
            unit.process(&input[at..at + after.len()], &mut after);
            // The clocks line up on every other sample of the unbroken run.
            assert!(after.iter().any(|y| y[0] > 0.1), "lost impulse at {at}");
            assert!(after.iter().eq(reference[at + 1..].iter().step_by(2)), "misaligned at {at}");
        }
    }

    #[test]
    fn narrowing_the_converter_delay_does_not_skip_the_answer() {
        let response = Response::from_samples(&[[1., 0.]], 48000).unwrap();
        let mut unit = Convolver::new(&response, 8000);
        // At six internal samples per device frame the output filter holds
        // 48 samples of delay. The peak is already in it when the rate rises.
        let mut input = [0.; 96];
        input[0] = 1.;
        unit.process(&input, &mut [[0.; 2]; 96]);
        unit.listen(Listener::default(), 48000);
        let mut after = [[0.; 2]; 128];
        unit.process(&[0.; 128], &mut after);
        assert!(after.iter().any(|frame| frame[0] > 0.4));
    }

    #[test]
    fn every_early_tap_has_four_distinct_gains() {
        let table = Energy { early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0; 3] };
        for center in 0..4 {
            let mut gain = [0.; 4];
            gain[center] = 1.;
            let bounce = Bounce { delay: 0., gain, from: Vec3::RIGHT };
            let response = Response::from_energy(&table, &[bounce], 48000, 0.05).unwrap();
            let mut input = [0.; 1024];
            input[0] = 1.;
            let out = render(&response, &input, 48000, 127);
            let powers = crate::BANDS.map(|hz| {
                let turn = std::f32::consts::TAU * hz / 48000.;
                let mut sum = Complex32::default();
                for (i, y) in out.iter().enumerate() {
                    sum += Complex32::from_polar(y[1], turn * i as f32);
                }
                sum.norm_sqr()
            });
            for (i, power) in powers.iter().enumerate() {
                if i != center {
                    assert!(powers[center] > 1.5 * power, "band {center}, {powers:?}");
                }
            }
        }
    }

    #[test]
    fn all_taps_wrap_without_losing_a_sample_at_a_callback_boundary() {
        let table = Energy { early: [[[210; 4]; 20]; 4], late: [[200; 92]; 4], from: [12, 0, 34] };
        let taps: [Bounce; 24] = std::array::from_fn(|i| Bounce {
            delay: i as f32 / 115.,
            gain: [0.04, 0.03, 0.025, 0.01],
            from: if i % 2 == 0 { Vec3::RIGHT } else { Vec3::LEFT },
        });
        let response = Response::from_energy(&table, &taps, 48000, 0.4).unwrap();
        let mut input: Vec<_> = (0..37000).map(|i| (i * 71 % 257) as f32 * 0.001).collect();
        let expected = render(&response, &input, 48000, 1);
        assert_eq!(render(&response, &input, 48000, 1497), expected);
        input[8191..8195].copy_from_slice(&[f32::NAN, f32::MAX, f32::INFINITY, f32::MIN]);
        let out = render(&response, &input, 48000, 441);
        input[8191..8195].fill(0.);
        assert_eq!(render(&response, &input, 48000, 512), out);
    }

    #[test]
    fn storage_is_bounded_and_shared_between_plays() {
        // Count the sample buffers and spectra. The two FFT plans, one sinc
        // table and one set of noise bands are shared across all rooms.
        fn level<const N: usize>(level: &Level<N>) -> usize {
            let fft = &level.transform;
            size_of_val(&*level.history)
                + size_of_val(&*level.previous)
                + size_of_val(&*fft.samples)
                + size_of_val(&*fft.bins)
                + size_of_val(&*fft.scratch)
        }
        let table = Energy { early: [[[230; 4]; 20]; 4], late: [[218; 92]; 4], from: [0; 3] };
        let taps = [Bounce { delay: 0.2, gain: [0.1; 4], from: Vec3::LEFT }; 24];
        for seconds in [2, 6] {
            let response = Response::from_energy(&table, &taps, 48000, seconds as f32).unwrap();
            let conv = Convolver::new(&response, 96000);
            let (past, answer) = (&*conv.past, &conv.answer);
            let tail = &past.tail;
            assert!(Arc::ptr_eq(&response.parts, &answer.response.parts));
            let ir = &response.parts;
            let shared = size_of_val(&*ir.head)
                + size_of_val(&*ir.tail)
                + ir.cut.as_deref().map_or(0, size_of_val)
                + size_of_val(&*ir.directions)
                + ir.directions.iter().map(|d| size_of_val(&*d.parts)).sum::<usize>()
                + size_of_val(&*response.early);
            let local = size_of_val(&conv)
                + size_of_val(past)
                + size_of_val(&*past.banded.ring)
                + size_of_val(&*past.sum)
                + size_of_val(&*past.input)
                + level(&past.head)
                + level(&tail.level)
                + 2 * size_of_val(&*tail.sum)
                + size_of_val(&*tail.gather)
                + size_of_val(&*answer.output)
                + size_of_val(&*answer.taps)
                + size_of_val(&*answer.directions)
                + answer.directions.iter().map(|(_, v)| size_of_val(&**v)).sum::<usize>()
                + answer
                    .wet
                    .iter()
                    .chain(&tail.playing)
                    .chain(&tail.ready)
                    .chain(&tail.next)
                    .chain(&tail.leaving)
                    .map(|v| size_of_val(&**v))
                    .sum::<usize>();
            eprintln!("{seconds} s with 24 taps: {shared} shared bytes, {local} per play, {} total", shared + local);
            // The past always holds six seconds, for whatever response comes next.
            assert!(local < 3 * 1024 * 1024 && shared < (seconds + 1) * 1024 * 1024);
        }
    }
}
