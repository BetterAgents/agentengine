//! Overlap-save in two sizes. The first 8192 samples leave two whole long blocks
//! before the rest is heard. Gather for one, do the work during the next.
use crate::{Bounce, Frame, Listener, Response};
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

/// A ring of input spectra. One forward transform feeds both ears.
struct Level<const N: usize> {
    transform: Transform<N>,
    previous: Vec<f32>,
    history: Box<[Bins<N>]>,
    newest: usize,
    sum: Box<[Bins<N>; 2]>,
}

impl<const N: usize> Level<N> {
    fn new(count: usize) -> Self {
        Self {
            transform: Transform::new(),
            previous: vec![0.; N - 1],
            history: vec![Bins::ZERO; count].into(),
            newest: 0,
            sum: Box::new([Bins::ZERO, Bins::ZERO]),
        }
    }

    fn push(&mut self, input: &[f32]) {
        let (before, now) = self.transform.samples.split_at_mut(N - 1);
        before.copy_from_slice(&self.previous);
        now.copy_from_slice(input);
        self.previous.copy_from_slice(input);
        self.newest = self.newest.checked_sub(1).unwrap_or(self.history.len() - 1);
        self.transform.analyze(&mut self.history[self.newest]);
        for ear in &mut *self.sum {
            ear.re.fill(0.);
            ear.im.fill(0.);
        }
    }

    fn add(&mut self, parts: &[[Bins<N>; 2]], range: Range<usize>, cut: Option<&[Bins<N>; 2]>) {
        let count = self.history.len();
        for k in range {
            let x = &self.history[(self.newest + k) % count];
            let h = if k + 1 == count { cut.unwrap_or(&parts[k]) } else { &parts[k] };
            self.sum[0].add_product(x, &h[0]);
            self.sum[1].add_product(x, &h[1]);
        }
    }

    fn read(&mut self, ear: usize, out: &mut [f32]) {
        self.transform.synthesize(&self.sum[ear], out);
    }

    fn mono(&mut self, parts: &[Bins<N>], out: &mut [f32]) {
        let sum = &mut self.sum[0];
        sum.re.fill(0.);
        sum.im.fill(0.);
        for (k, h) in parts.iter().enumerate() {
            sum.add_product(&self.history[(self.newest + k) % self.history.len()], h);
        }
        self.transform.synthesize(sum, out);
    }
}

struct Tail {
    level: Level<BIG>,
    step: usize,
    gather: Vec<f32>,
    ready: [Vec<f32>; 2],
    next: [Vec<f32>; 2],
}

impl Tail {
    fn new(frames: usize) -> Self {
        Self {
            level: Level::new(frames.div_ceil(LONG)),
            step: 0,
            gather: vec![0.; LONG],
            ready: std::array::from_fn(|_| vec![0.; LONG]),
            next: std::array::from_fn(|_| vec![0.; LONG]),
        }
    }

    fn advance(&mut self, parts: &Parts, limited: bool, input: &[f32], wet: &mut [Vec<f32>; 2]) {
        let step = self.step;
        match step {
            0 => {
                std::mem::swap(&mut self.ready, &mut self.next);
                self.level.push(&self.gather);
            }
            1..=5 => {
                let count = self.level.history.len();
                let range = count * (step - 1) / 5..count * step / 5;
                self.level.add(&parts.tail, range, if limited { parts.cut.as_deref() } else { None });
            }
            _ => self.level.read(step - 6, &mut self.next[step - 6]),
        }
        let here = step * BLOCK..(step + 1) * BLOCK;
        self.gather[here.clone()].copy_from_slice(input);
        for (ear, long) in wet.iter_mut().zip(&self.ready) {
            for (y, x) in ear.iter_mut().zip(&long[here.clone()]) {
                *y += x;
            }
        }
        self.step = (step + 1) % 8;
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

struct Reflections {
    taps: Vec<Tap>,
    ring: Vec<[f32; 4]>,
    at: usize,
    low: [f32; 3],
    poles: [f32; 3],
}

impl Reflections {
    fn new(early: &[Bounce], rate: u32) -> Self {
        let taps: Vec<_> = early
            .iter()
            .map(|bounce| {
                // The four bands are low, the differences of adjacent lows, and
                // the remainder. Equal gains therefore give exactly the input.
                let [a, b, c, d] = bounce.gain;
                Tap {
                    delay: (bounce.delay * rate as f32).round() as usize,
                    weight: [a - b, b - c, c - d, d].map(|v| v * std::f32::consts::FRAC_1_SQRT_2),
                    pan: Pan::new(bounce.from),
                }
            })
            .collect();
        // Room for a whole new block without overwriting the oldest tap.
        let size = taps.iter().map(|tap| tap.delay + BLOCK).max().unwrap_or(0);
        let poles = [250., 1000., 4000.].map(|hz| 1. - real::expf(-std::f32::consts::TAU * hz / rate as f32));
        Self { taps, ring: vec![[0.; 4]; size.next_power_of_two()], at: 0, low: [0.; 3], poles }
    }

    #[inline]
    fn apply(&mut self, input: &[f32], out: &mut [Frame]) {
        if self.taps.is_empty() {
            return;
        }
        let mask = self.ring.len() - 1;
        for (input, out) in input.chunks(BLOCK).zip(out.chunks_mut(BLOCK)) {
            let at = self.at;
            for &x in input {
                let x = clean(x);
                for (low, pole) in self.low.iter_mut().zip(self.poles) {
                    *low += pole * (x - *low);
                    if low.is_subnormal() {
                        *low = 0.;
                    }
                }
                self.ring[self.at] = [self.low[0], self.low[1], self.low[2], x];
                self.at = (self.at + 1) & mask;
            }
            // Mix a run of consecutive samples from each tap. Only a wrap
            // around the ring breaks that run in two.
            for tap in &mut self.taps {
                let start = at.wrapping_sub(tap.delay) & mask;
                let n = out.len().min(self.ring.len() - start);
                tap.mix(&self.ring[start..start + n], &mut out[..n]);
                if n < out.len() {
                    tap.mix(&self.ring[..out.len() - n], &mut out[n..]);
                }
            }
        }
    }
}

// Leave headroom for the unnormalized FFT and the sums. A broken send must
// not poison every partition for the next six seconds.
fn clean(x: f32) -> f32 {
    if x.abs() < 1e20 { x } else { 0. }
}

struct Engine {
    response: Response,
    head: Level<SMALL>,
    tail: Option<Tail>,
    input: Vec<f32>,
    wet: [Vec<f32>; 2],
    used: usize,
    early: Reflections,
    directions: Vec<(Pan, Vec<f32>)>,
    pan: Pan,
    right: Vec3,
    first: bool,
}

impl Engine {
    fn new(response: &Response) -> Self {
        let parts = &response.parts;
        let head = parts.directions.iter().map(|d| d.parts.len()).fold(parts.head.len(), usize::max);
        Self {
            response: response.clone(),
            head: Level::new(head),
            tail: (!parts.tail.is_empty()).then(|| Tail::new(response.frames - HEAD)),
            input: vec![0.; BLOCK],
            wet: std::array::from_fn(|_| vec![0.; BLOCK]),
            used: 0,
            early: Reflections::new(&response.early, response.rate),
            directions: parts.directions.iter().map(|d| (Pan::new(d.from), vec![0.; BLOCK])).collect(),
            pan: Pan::new(response.from),
            right: Vec3::ZERO,
            first: true,
        }
    }

    fn turn(&mut self, right: Vec3) {
        if right == self.right || !right.is_finite() {
            return;
        }
        self.right = right;
        self.pan.turn(right, self.first);
        for tap in &mut self.early.taps {
            tap.pan.turn(right, self.first);
        }
        for (pan, _) in &mut self.directions {
            pan.turn(right, self.first);
        }
    }

    #[inline]
    fn sample(&mut self, x: f32) -> Frame {
        self.first = false;
        // While collecting an input block, play the answer to the preceding
        // one. Specular reflections do not have to wait for a transform.
        let i = self.used;
        let gain = self.pan.next();
        let mut wet = [self.wet[0][i] * gain[0], self.wet[1][i] * gain[1]];
        for (pan, signal) in &mut self.directions {
            let [l, r] = pan.next();
            wet[0] += signal[i] * l;
            wet[1] += signal[i] * r;
        }
        self.input[i] = x;
        self.used += 1;
        if self.used == BLOCK {
            self.advance();
            self.used = 0;
        }
        wet
    }

    fn advance(&mut self) {
        let parts = &self.response.parts;
        if !self.head.history.is_empty() {
            self.head.push(&self.input);
        }
        if parts.head.is_empty() {
            self.wet[0].fill(0.);
            self.wet[1].fill(0.);
        } else {
            self.head.add(&parts.head, 0..parts.head.len(), None);
            for (ear, out) in self.wet.iter_mut().enumerate() {
                self.head.read(ear, out);
            }
        }
        for (d, (_, out)) in parts.directions.iter().zip(&mut self.directions) {
            self.head.mono(&d.parts, out);
        }
        if let Some(tail) = &mut self.tail {
            tail.advance(parts, self.response.limited(), &self.input, &mut self.wet);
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

pub(crate) struct Convolver {
    engine: Engine,
    level: f32,
    step: f32,
    left: usize,
    device: u32,
    phase: u32,
    delay: f32,
    bridge: usize,
    partial: f32,
    at: usize,
    pending: Box<[f32; HISTORY]>,
    output: Box<[Frame; HISTORY]>,
    window: Window,
}

impl Convolver {
    pub fn new(response: &Response, rate: u32) -> Self {
        let mut this = Self {
            engine: Engine::new(response),
            level: response.level,
            step: 0.,
            left: 0,
            device: response.rate,
            phase: 0,
            delay: 0.,
            bridge: 0,
            partial: 0.,
            at: 0,
            pending: Box::new([0.; HISTORY]),
            output: Box::new([[0.; 2]; HISTORY]),
            window: window(),
        };
        this.listen(Listener::default(), rate);
        this
    }

    pub fn listen(&mut self, listener: Listener, rate: u32) {
        self.engine.turn(listener.basis.x());
        let device = rate.clamp(8000, 192000);
        if self.device != device {
            // Only the denominator of the fractional response frame changes.
            self.phase = (u64::from(self.phase) * u64::from(device) / u64::from(self.device)) as u32;
            self.device = device;
        }
    }

    fn direct_share(&self) -> f32 {
        self.bridge.min(BRIDGE) as f32 / BRIDGE as f32
    }

    fn bridge_output(&self, first: usize, out: &mut Frame) {
        // Average all the ticks in this device frame. With no tick,
        // hold the last completed frame instead.
        let count = (self.at.wrapping_sub(first) % HISTORY).max(1);
        let mut direct = self.output[self.at];
        for i in 1..count {
            let earlier = self.output[self.at.wrapping_sub(i) % HISTORY];
            direct[0] += earlier[0];
            direct[1] += earlier[1];
        }
        let share = self.direct_share();
        for (sample, sum) in out.iter_mut().zip(direct) {
            *sample = *sample * (1. - share) + sum * (share / count as f32);
        }
    }

    pub fn set_level(&mut self, level: f32) {
        self.engine.response.level = level;
        self.step = (level - self.level) / BLOCK as f32;
        self.left = BLOCK;
    }

    pub fn process(&mut self, input: &[f32], out: &mut [Frame]) {
        self.convolve(input, out);
        if self.left > 0 || self.level != 1. {
            for frame in out.iter_mut().take(input.len()) {
                frame[0] *= self.level;
                frame[1] *= self.level;
                if self.left > 0 {
                    self.left -= 1;
                    self.level += self.step;
                    if self.left == 0 {
                        self.level = self.engine.response.level;
                    }
                }
            }
        }
    }

    fn convolve(&mut self, input: &[f32], out: &mut [Frame]) {
        if input.is_empty() || out.is_empty() {
            return;
        }
        let rate = self.engine.response.rate;
        // Once conversion has started, even a switch back to the native rate
        // must play the samples still in flight on both sides of the FFT.
        if rate == self.device && self.delay == 0. {
            for (&x, y) in input.iter().zip(out.iter_mut()) {
                *y = self.engine.sample(clean(x));
            }
            self.engine.early.apply(input, out);
            // A faster device may ask for output before the next tick.
            self.output[self.at] = out[input.len().min(out.len()) - 1];
            return;
        }
        // An integer remainder keeps the two clocks together across any split.
        let step = rate as f32 / self.device as f32;
        let bandwidth = (self.device as f32 / rate as f32).min(1.);
        let radius = RADIUS / bandwidth;
        if self.delay == 0. {
            self.delay = radius;
            if !self.engine.first {
                // Keep the undelayed path until both filters are full, then
                // fade to their answers. Replaying a whole filter of past
                // samples here would repeat attacks and jump back in phase.
                self.bridge = (2. * radius).ceil() as usize + BRIDGE;
            }
        }
        for (&x, y) in input.iter().zip(out) {
            // Move the centre gradually after a change of bandwidth. An
            // instant change could skip or replay a whole stretch of sound.
            self.delay += (radius - self.delay).clamp(-step / 64., step / 64.);
            self.phase += rate;
            // Deposit this input's contributions now, at the rate at which
            // it arrived. They survive even a switch before the next tick.
            let centre = self.delay + self.phase as f32 / self.device as f32;
            let x = clean(x);
            let value = x * step.min(1.);
            weights(self.window, bandwidth, centre, |i, w| {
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
                let mut wet = self.engine.sample(sample);
                self.engine.early.apply(&[sample], std::slice::from_mut(&mut wet));
                self.output[self.at] = wet;
            }
            let ago = self.delay - self.phase as f32 / self.device as f32;
            *y = interpolate(self.window, bandwidth, ago, |i| {
                if i < 0 { [0.; 2] } else { self.output[self.at.wrapping_sub(i as usize) % HISTORY] }
            });
            if self.bridge > 0 {
                self.partial += x * left;
                self.bridge_output(first, y);
            }
        }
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
        for seconds in [2, 6] {
            let frames = seconds * 48000 - HEAD;
            let mut ir = vec![[0.; 2]; frames + HEAD];
            for part in ir[HEAD..].chunks_mut(LONG) {
                part[0] = [1.; 2];
            }
            let parts = Parts::new(&ir, 48000);
            let mut tail = Tail::new(frames);
            let count = tail.level.history.len();
            // Each unit of DC in the running total counts exactly one
            // partition. The first push wraps newest from zero to the end.
            for x in &mut tail.level.history {
                x.re[0] = 1.;
            }
            tail.gather[0] = 1.;
            let mut wet = [vec![0.; BLOCK], vec![0.; BLOCK]];
            for phase in 0..8 {
                tail.advance(&parts, false, &[0.; BLOCK], &mut wet);
                assert_eq!(tail.level.newest, count - 1);
                let expected = phase.min(5) * count / 5;
                for ear in 0..2 {
                    let summed = tail.level.sum[ear].re[0] * (2 * LONG) as f32;
                    assert_eq!(summed, expected as f32, "{seconds} s, phase {phase}");
                    assert_eq!(tail.next[ear][0] != 0., phase >= 6 + ear);
                }
            }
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
        assert_eq!(unit.delay, 0.);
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
                + size_of_val(&*level.sum)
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
            let e = &conv.engine;
            let t = e.tail.as_ref().unwrap();
            assert!(Arc::ptr_eq(&response.parts, &e.response.parts));
            let ir = &response.parts;
            let shared = size_of_val(&*ir.head)
                + size_of_val(&*ir.tail)
                + ir.cut.as_deref().map_or(0, size_of_val)
                + size_of_val(&*ir.directions)
                + ir.directions.iter().map(|d| size_of_val(&*d.parts)).sum::<usize>()
                + size_of_val(&*response.early);
            let local = size_of_val(&conv)
                + size_of_val(&*conv.pending)
                + size_of_val(&*conv.output)
                + size_of_val(&*e.early.taps)
                + size_of_val(&*e.early.ring)
                + size_of_val(&*e.directions)
                + e.directions.iter().map(|(_, v)| size_of_val(&**v)).sum::<usize>()
                + level(&e.head)
                + level(&t.level)
                + size_of_val(&*e.input)
                + size_of_val(&*t.gather)
                + e.wet.iter().chain(&t.ready).chain(&t.next).map(|v| size_of_val(&**v)).sum::<usize>();
            eprintln!("{seconds} s with 24 taps: {shared} shared bytes, {local} per play, {} total", shared + local);
            assert!(shared + local < (seconds + 2) * 1024 * 1024);
        }
    }
}
