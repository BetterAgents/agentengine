//! What answers in a room, prepared before it reaches the audio callback.
use crate::{Frame, Listener, Reverb, convolve, reverb};
use agentengine_core::{Fault, Result, Vec3, math::real};
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
};

const RATE: u32 = 48000;
// Give the top octave room above and below its 8 kHz centre, even if the
// first device cannot reproduce it. A later device may have a higher rate.
const SCENE_MIN_RATE: u32 = 32000;
pub(super) const SECONDS: usize = 6;
const TAPS: usize = 24;

/// What a slot of [`Controller::room`](crate::Controller::room) plays.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// Early taps and a network of delays.
    Network(Reverb),
    /// An impulse response.
    Response(Response),
}

impl Place {
    pub(crate) fn check(&self) -> Result<()> {
        match self {
            Self::Network(reverb) => reverb.check(),
            Self::Response(_) => Ok(()),
        }
    }

    /// Decide once when accepting a new room, never while it is sounding.
    pub(crate) fn limited(&self, load: f32) -> Self {
        let mut room = self.clone();
        if let Self::Response(response) = &mut room
            && load > 0.5
            && response.frames > 2 * response.rate as usize
        {
            response.frames = 2 * response.rate as usize;
            response.limited = true;
        }
        room
    }
}

/// The mixer owns each unit in one box, returned to the controller for destruction.
#[allow(clippy::large_enum_variant, reason = "the unit is already boxed")]
pub(crate) enum Unit {
    Network(reverb::Unit),
    Response(convolve::Convolver),
}

impl Unit {
    pub fn new(room: &Place, rate: u32) -> Self {
        match room {
            Place::Network(reverb) => Self::Network(reverb::Unit::new(reverb, rate)),
            Place::Response(response) => Self::Response(convolve::Convolver::new(response, rate)),
        }
    }

    pub fn listen(&mut self, listener: Listener, rate: u32) {
        if let Self::Response(unit) = self {
            unit.listen(listener, rate);
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut [Frame]) {
        match self {
            Self::Network(unit) => unit.process(input, out),
            Self::Response(unit) => unit.process(input, out),
        }
    }
}

/// Band centres in Hz, low to high.
pub const BANDS: [f32; 4] = [125., 500., 2000., 8000.];

/// How loudly a place answers over time. Zero is silence, otherwise -96 dB plus 0.376 dB per step.
/// Each byte is a level, independent of the length of its bin. Exclude the separate [`Bounce`]s.
#[derive(Clone, Debug, PartialEq)]
pub struct Energy {
    /// Band, 10 ms step, then direction in the world (+X, +Z, -X, -Z).
    /// Powers add, so divide an all-around amplitude by two for each direction.
    pub early: [[[u8; 4]; 20]; 4],
    /// Band, then steps beginning at `0.2 * 1.0435^step` seconds.
    pub late: [[u8; 92]; 4],
    /// Direction of the tail. A length of 127 puts all of it there.
    pub from: [i8; 3],
}

/// One early reflection. A response takes at most 24.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounce {
    /// Seconds after the direct sound, from 0 to 0.2.
    pub delay: f32,
    /// Linear gain in each of the four [`BANDS`], from 0 to 4.
    pub gain: [f32; 4],
    /// Direction from the listener in world space, of length at most one.
    pub from: Vec3,
}

/// An immutable stereo response. Clones share its spectra. Convolution adds
/// one block of delay (512 response frames). Early taps keep their own delays.
/// When the device rate differs, conversion adds 16 frames at the lower rate.
/// Once active, the converter stays on for this play so a device change
/// preserves sound already on its way through the filters.
#[derive(Clone)]
pub struct Response {
    pub(super) parts: Arc<convolve::Parts>,
    pub(super) rate: u32,
    pub(super) frames: usize,
    pub(super) early: Arc<[Bounce]>,
    pub(super) from: Vec3,
    pub(super) level: f32,
    /// Zero keeps the usual value comparison for unkeyed responses.
    owner: u64,
    limited: bool,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("rate", &self.rate)
            .field("frames", &self.frames)
            .field("early", &self.early)
            .field("from", &self.from)
            .field("level", &self.level)
            .field("limited", &self.limited)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Response {
    fn eq(&self, other: &Self) -> bool {
        self.level == other.level && self.same_filters(other)
    }
}

impl Response {
    pub(crate) fn same_filters(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.rate == other.rate
            && self.frames == other.frames
            && self.limited == other.limited
            && self.from == other.from
            && self.early == other.early
            && (Arc::ptr_eq(&self.parts, &other.parts) || self.parts == other.parts)
    }
}

fn checked_rate(rate: u32) -> Result<u32> {
    if !(8000..=192000).contains(&rate) {
        return Err(Fault::new(format!("invalid response rate {rate} Hz")).fix("use 8000 to 192000 Hz"));
    }
    Ok(rate.min(RATE))
}

fn check_scene(energy: &Energy, early: &[Bounce], rate: u32, seconds: f32) -> Result<u32> {
    let rate = checked_rate(rate)?;
    if !seconds.is_finite() || seconds <= 0. {
        return Err(Fault::new(format!("invalid response length {seconds} s")).fix("use a positive number of seconds"));
    }
    if early.len() > TAPS {
        return Err(Fault::new(format!("{} early echoes", early.len())).fix(format!("keep the loudest {TAPS}")));
    }
    for (i, echo) in early.iter().enumerate() {
        if !(0. ..=0.2).contains(&echo.delay)
            || !echo.gain.iter().all(|g| (0. ..=4.).contains(g))
            || !echo.from.is_finite()
            || echo.from.length() > 1.000001
        {
            return Err(Fault::new(format!("invalid early echo {i}: {echo:?}"))
                .fix("use 0 to 0.2 s, four gains from 0 to 4 and a direction of length at most 1"));
        }
    }
    // Allow rounding of a unit vector to the three nearest bytes.
    if energy.from.map(|v| i32::from(v).pow(2)).iter().sum::<i32>() > 128 * 128 {
        return Err(Fault::new(format!("invalid echo direction {:?}", energy.from)).fix("use a length of at most 127"));
    }
    Ok(rate.max(SCENE_MIN_RATE))
}

impl Response {
    /// Prepare a response from an energy table and early reflections, up to six seconds.
    /// Supply a rate from 8 to 192 kHz. Synthesis uses 32 to 48 kHz so all
    /// four bands survive. The mixer converts to the current device rate.
    /// Use [`Self::prepare`] when preparing a room during play.
    pub fn from_energy(energy: &Energy, early: &[Bounce], rate: u32, seconds: f32) -> Result<Self> {
        let rate = check_scene(energy, early, rate, seconds)?;
        Ok(Self::scene(energy, early, rate, seconds, false))
    }

    fn scene(energy: &Energy, early: &[Bounce], rate: u32, seconds: f32, overloaded: bool) -> Self {
        let limited = overloaded && seconds > 2.;
        let seconds = seconds.min(if limited { 2. } else { SECONDS as f32 });
        let frames = ((seconds * rate as f32).round() as usize).max(1);
        let parts = noise(rate).shape(energy, frames);
        let [x, y, z] = energy.from.map(|v| f32::from(v) / 127.);
        let from = Vec3::new(x, y, z);
        Self {
            parts: Arc::new(parts),
            rate,
            frames,
            early: Arc::from(early),
            from: if from.length() > 1. { from.normalized() } else { from },
            level: 1.,
            owner: 0,
            limited,
        }
    }

    /// Start making a scene response away from the game and mixer. Poll the
    /// receiver with `try_recv` and give the result to [`crate::Controller::room`].
    /// At most two jobs run at once. Pass [`crate::Controller::load`] as
    /// `load`. A value above 0.5 limits the response to its first two seconds.
    pub fn prepare(
        energy: Energy,
        early: Vec<Bounce>,
        rate: u32,
        seconds: f32,
        load: f32,
    ) -> Result<Receiver<Result<Self>>> {
        let rate = check_scene(&energy, &early, rate, seconds)?;
        if !load.is_finite() || load < 0. {
            return Err(Fault::new(format!("invalid mixer load {load}")).fix("pass Controller::load()"));
        }
        Self::worker(move || Ok(Self::scene(&energy, &early, rate, seconds, load > 0.5)))
    }

    /// Prepare an already trimmed recording off the game and mixer threads. Accepts up to six
    /// seconds as they are, shares the two workers with [`Self::prepare`] and returns the result the same way.
    pub fn prepare_samples(stereo: Arc<[Frame]>, rate: u32) -> Result<Receiver<Result<Self>>> {
        checked_rate(rate)?;
        if stereo.is_empty() || stereo.len() > SECONDS * rate as usize {
            return Err(Fault::new(format!("{} response frames at {rate} Hz", stereo.len()))
                .fix("supply a nonempty recording of up to six seconds after trimming"));
        }
        Self::worker(move || Self::recorded(&stereo, rate, false))
    }

    fn worker(make: impl FnOnce() -> Result<Self> + Send + 'static) -> Result<Receiver<Result<Self>>> {
        let job = Job::take()?;
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("room response".into())
            .spawn(move || {
                let response = make();
                drop(job);
                let _ = tx.send(response);
            })
            .map_err(|error| Fault::new(format!("cannot start the echo worker: {error}")).fix("use Place::Network"))?;
        Ok(rx)
    }

    /// Prepare a stereo recording at 8 to 192 kHz. Trim leading silence (100 dB
    /// below the peak) and keep up to six seconds at up to 48 kHz. Scale both
    /// ears together to a combined impulse energy of 0.25, close to [`Reverb::HALL`].
    /// Leave the direct sound out of a room: the mixer plays the dry one beside it.
    pub fn from_samples(stereo: &[Frame], rate: u32) -> Result<Self> {
        Self::recorded(stereo, rate, true)
    }

    fn recorded(stereo: &[Frame], rate: u32, trim: bool) -> Result<Self> {
        let internal = checked_rate(rate)?;
        let mut peak = 0f32;
        for (i, frame) in stereo.iter().enumerate() {
            if !frame.iter().all(|v| v.is_finite()) {
                return Err(Fault::new(format!("non-finite response at frame {i}")).fix("use finite PCM samples"));
            }
            peak = peak.max(frame[0].abs()).max(frame[1].abs());
        }
        let silence = peak * 0.00001;
        let start = stereo.iter().position(|s| s[0].abs().max(s[1].abs()) > silence).ok_or_else(|| {
            Fault::new("the room recording is silent").fix("give it an impulse and its answer in the room")
        })?;
        let start = if trim { start } else { 0 };
        let end = stereo.len().min(start + SECONDS * rate as usize);
        let mut samples = if rate > RATE {
            convolve::downsample(&stereo[start..end], rate, peak)
        } else {
            stereo[start..end].to_vec()
        };
        // Total energy for the two ears together, like Reverb::early and late.
        // A hall's 0.25 early and 0.42 late combine to just under 0.5.
        let power: f64 = samples.iter().flatten().map(|&x| f64::from(x).powi(2)).sum();
        if power == 0. {
            return Err(Fault::new("no response below 24 kHz").fix("use a recording in the audible range"));
        }
        let gain = 0.5 / power.sqrt();
        for sample in samples.iter_mut().flatten() {
            *sample = (f64::from(*sample) * gain) as f32;
        }
        Ok(Self {
            parts: Arc::new(convolve::Parts::new(&samples, internal)),
            frames: samples.len(),
            rate: internal,
            early: Arc::default(),
            from: Vec3::ZERO,
            level: 1.,
            owner: 0,
            limited: false,
        })
    }

    /// Start a different room with the same prepared filters. The mixer
    /// fades to it and checks its load again, even at the same level. Sounds
    /// from before keep their tail if both responses have the same rate and
    /// the slot was not emptied with `None` in between. A bake shortened
    /// during preparation still has that length.
    /// Keep the result for that room and adjust it with [`Self::with_level`].
    pub fn for_room(&self) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { owner: NEXT.fetch_add(1, Ordering::Relaxed), ..self.clone() }
    }

    /// The same response at a new wet level from 0 to 4. Shares all filters with the original.
    /// A level change in a playing slot takes 512 response frames and preserves echoes still on their way.
    pub fn with_level(&self, level: f32) -> Result<Self> {
        if !(0. ..=4.).contains(&level) {
            return Err(Fault::new(format!("invalid response level {level}")).fix("use a level from 0 to 4"));
        }
        Ok(Self { level, ..self.clone() })
    }

    /// The duration in use, after trimming and applying any load limit.
    pub fn seconds(&self) -> f32 {
        self.frames as f32 / self.rate as f32
    }

    /// Whether high mixer load shortened the response to two seconds.
    pub fn limited(&self) -> bool {
        self.limited
    }
}

// A permit travels in the closure, so it also comes back if creation of the thread fails.
struct Job;
static JOBS: AtomicUsize = AtomicUsize::new(0);

impl Job {
    fn take() -> Result<Self> {
        JOBS.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < crate::ROOMS).then_some(n + 1))
            .map(|_| Self)
            .map_err(|_| Fault::new("both echo workers are busy").fix("keep the current room and try again later"))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        JOBS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// One set of carriers is enough for successive rooms. This cache is only touched
/// by the constructors, never by a playing unit. Changing rates replaces its entry.
struct Noise {
    rate: u32,
    bands: [Band; 4],
}

struct Band {
    early: Vec<[f32; 4]>,
    late: Vec<Frame>,
}

fn noise(rate: u32) -> Arc<Noise> {
    static KEPT: Mutex<Option<Arc<Noise>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(noise) = kept.as_ref()
        && noise.rate == rate
    {
        return noise.clone();
    }
    let noise = Arc::new(Noise::new(rate));
    *kept = Some(noise.clone());
    noise
}

/// A part of a filter: the sign of the middle sample, the gain and the two of the way back.
type Pass = [f32; 4];

/// A high or low pass of the second order, 3 dB down at its edge with a `q` of 0.7071.
fn pass(high: bool, hz: f32, q: f32, rate: u32) -> Pass {
    let (s, c) = real::sincosf(std::f32::consts::TAU * (hz / rate as f32));
    let (sign, alpha) = (if high { -1. } else { 1. }, s / (2. * q));
    let whole = 1. + alpha;
    [sign, (1. - sign * c) / 2. / whole, 2. * c / whole, (alpha - 1.) / whole]
}

/// What lies around one of the [`BANDS`]. Two neighbours meet halfway and are steep there (24 dB an octave), or else
/// the slower one would still be heard in the other after that has died away. Together they are as loud there as in
/// the middle. The two outer ends have no neighbour and are half as steep.
fn passes(band: usize, rate: u32) -> Vec<Pass> {
    let mut all = Vec::with_capacity(4);
    // Those of a Butterworth filter of the fourth order.
    let steep = [0.541_196_1, 1.306_563];
    match band {
        0 => all.push(pass(true, 62.5, std::f32::consts::FRAC_1_SQRT_2, rate)),
        _ => all.extend(steep.map(|q| pass(true, BANDS[band] / 2., q, rate))),
    }
    match band {
        // Half an octave up, which stays below half of the lowest rate.
        3 => all.push(pass(false, 11_314., std::f32::consts::FRAC_1_SQRT_2, rate)),
        _ => all.extend(steep.map(|q| pass(false, BANDS[band] * 2., q, rate))),
    }
    all
}

/// The last two samples that went into each of up to four passes, and that came out at the end.
type Past<const C: usize> = [[[f32; C]; 2]; 5];

/// The next sample of each channel.
fn filter<const C: usize>(passes: &[Pass], past: &mut Past<C>, mut x: [f32; C]) -> [f32; C] {
    for (i, [sign, g, a, b]) in passes.iter().enumerate() {
        let ([x1, x2], [y1, y2]) = (past[i], past[i + 1]);
        let y = std::array::from_fn(|c| g * (x[c] + sign * 2. * x1[c] + x2[c]) + a * y1[c] + b * y2[c]);
        past[i] = [x, x1];
        x = y;
    }
    past[passes.len()] = [x, past[passes.len()][0]];
    x
}

/// Make directions orthogonal in each 10 ms bin, since the next bin can
/// have a different set of gains. For the stereo tail use a longer window
/// of five cycles of the lowest tone. Keep filter state across all windows.
fn carriers<const C: usize>(
    white: &mut impl FnMut() -> f32,
    passes: &[Pass],
    rate: usize,
    count: usize,
) -> Vec<[f32; C]> {
    let mut noise = vec![[0.; C]; count];
    // The part of white noise that comes through. The answer to one click has died away after 0.2 s.
    let mut past = [[[0.; 1]; 2]; 5];
    let through = |i| filter(passes, &mut past, [f32::from(i == 0)])[0].powi(2);
    let g: f32 = (0..rate / 5).map(through).sum();
    let mut past = [[[0.; C]; 2]; 5];
    let per_second = if C == 4 { 100 } else { 25 };
    let mut start = 0;
    for i in 1..=(count * per_second).div_ceil(rate) {
        let end = count.min(i * rate / per_second);
        let window = &mut noise[start..end];
        start = end;
        for sample in &mut *window {
            *sample = filter(passes, &mut past, std::array::from_fn(|_| white()));
        }
        let target = g * window.len() as f32 / (0.02 * rate as f32);
        for i in 0..C {
            if C == 4 {
                for j in 0..i {
                    let common = window.iter().map(|s| s[i] * s[j]).sum::<f32>() / target;
                    for sample in &mut *window {
                        sample[i] -= common * sample[j];
                    }
                }
            }
            let power = window.iter().map(|s| s[i] * s[i]).sum::<f32>();
            let scale = (target / power.max(1e-12)).sqrt();
            for sample in &mut *window {
                sample[i] *= scale;
            }
        }
    }
    noise
}

impl Noise {
    fn new(rate: u32) -> Self {
        let mut seed = 1u32;
        let mut white = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 8388608. - 1.
        };
        let bands = [0, 1, 2, 3].map(|band| {
            // The two ears get independent samples. Amplitudes refer to 10 ms of reflected sound.
            let passes = passes(band, rate);
            let rate = rate as usize;
            Band {
                early: carriers(&mut white, &passes, rate, rate / 5),
                late: carriers(&mut white, &passes, rate, rate * SECONDS - rate / 5),
            }
        });
        Self { rate, bands }
    }

    fn shape(&self, energy: &Energy, frames: usize) -> convolve::Parts {
        let mut samples = vec![[0.; 2]; frames];
        let levels: [f32; 256] =
            std::array::from_fn(|i| if i == 0 { 0. } else { real::powf(10., (-96. + i as f32 * 0.376) / 20.) });
        let level = |v: u8| levels[usize::from(v)];
        let first = frames.min(self.rate as usize / 5);
        for (band, noise) in self.bands.iter().enumerate() {
            let mut start = first;
            let mut time = 0.2 * f64::from(self.rate);
            for &v in &energy.late[band] {
                time *= 1.0435;
                let end = frames.min(time.round() as usize);
                let gain = level(v);
                if gain != 0. {
                    for (y, x) in samples[start..end].iter_mut().zip(&noise.late[start - first..end - first]) {
                        y[0] += gain * x[0];
                        y[1] += gain * x[1];
                    }
                }
                start = end;
            }
        }
        let mut parts = convolve::Parts::new(&samples, self.rate);
        let mut early = vec![0.; first];
        for (i, from) in [Vec3::RIGHT, Vec3::BACK, Vec3::LEFT, Vec3::FORWARD].into_iter().enumerate() {
            early.fill(0.);
            for (band, noise) in self.bands.iter().enumerate() {
                let mut start = 0;
                for (k, directions) in energy.early[band].iter().enumerate() {
                    let end = early.len().min((k + 1) * self.rate as usize / 100);
                    let gain = level(directions[i]);
                    if gain != 0. {
                        for (y, x) in early[start..end].iter_mut().zip(&noise.early[start..end]) {
                            *y += gain * x[i];
                        }
                    }
                    start = end;
                }
            }
            parts.direction(from, &early);
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reverb::tests::{band, energy, falls_in};
    use agentengine_core::Basis;
    use std::f32::consts::TAU;

    const SILENT: Energy = Energy { early: [[[0; 4]; 20]; 4], late: [[0; 92]; 4], from: [0; 3] };
    const TAP: Bounce = Bounce { delay: 0.005, gain: [1.; 4], from: Vec3::RIGHT };

    fn decay(times: [f32; 4]) -> Energy {
        let mut table = SILENT;
        for (i, seconds) in times.into_iter().enumerate() {
            let byte = |t: f32, db: f32| ((96. - 6. - 60. * t / seconds + db) / 0.376).round() as u8;
            for (k, directions) in table.early[i].iter_mut().enumerate() {
                directions.fill(byte((k as f32 + 0.5) * 0.01, -6.0206));
            }
            let mut t = 0.2;
            for bin in &mut table.late[i] {
                *bin = byte(t * 1.02175, 0.);
                t *= 1.0435;
            }
        }
        table
    }

    fn click(response: &Response, device: u32, frames: usize, split: usize) -> Vec<Frame> {
        let mut unit = Unit::new(&Place::Response(response.clone()), device);
        let mut input = vec![0.; frames];
        input[0] = 1.;
        let mut out = vec![[f32::NAN; 2]; frames];
        for (x, y) in input.chunks(split).zip(out.chunks_mut(split)) {
            unit.process(x, y);
        }
        out
    }

    #[test]
    fn a_click_gives_back_six_seconds_of_the_recording() {
        let mut seed = 19u32;
        let mut sample = || {
            seed = seed.wrapping_mul(48271).wrapping_add(1);
            (seed >> 8) as f32 / 8388608. - 1.
        };
        let n = RATE as usize * 6;
        let mut recording = vec![[0.; 2]; 73];
        recording.extend((0..n + 1000).map(|_| [sample(), sample() * 0.3]));
        let response = Response::from_samples(&recording, RATE).unwrap();
        assert_eq!(response.seconds(), 6.);
        let raw = &recording[73..73 + n];
        let gain = 0.5 / energy(raw).sqrt();
        let out = click(&response, RATE, n + 1600, 512);
        assert_eq!(&out[..512], &[[0.; 2]; 512]);
        let error: f64 = out[512..]
            .iter()
            .flatten()
            .zip(raw.iter().flatten().copied().chain(std::iter::repeat(0.)))
            .map(|(&y, x)| (f64::from(y) - gain * f64::from(x)).powi(2))
            .sum();
        let db = 10. * (error / energy(&out)).log10();
        eprintln!("six-second stereo click error {db:.1} dB, returned level {:.5}", energy(&out).sqrt());
        assert!(db < -80.);
        assert!((energy(&out).sqrt() - 0.5).abs() < 1e-5);
        assert_eq!(click(&response, RATE, out.len(), 477), out);
    }

    #[test]
    fn the_same_table_has_the_same_bits_and_each_band_falls_in_two_seconds() {
        let table = decay([2.; 4]);
        for source in [48000, 44100, 96000, 32000, 16000, 8000] {
            let response = Response::from_energy(&table, &[], source, 3.).unwrap();
            // A low-rate device cannot play all four bands. Listen to the
            // same prepared response on a device that can, too.
            let rate = if source < SCENE_MIN_RATE { RATE } else { source };
            let out = click(&response, rate, 3 * rate as usize + 2048, 512);
            if source == RATE {
                let again = Response::from_energy(&table, &[], rate, 3.).unwrap();
                assert_eq!(response, again);
                assert_eq!(out, click(&again, rate, out.len(), 1));
            }
            let found = BANDS.map(|hz| falls_in(&band(&out, rate, hz), rate));
            eprintln!("prepared for {source} Hz, played at {rate} Hz, seconds for 60 dB at {BANDS:?} Hz: {found:.4?}");
            assert!(found.iter().all(|&t| (t - 2.).abs() <= 0.1));
            let late = &out[rate as usize / 5 + 2048..];
            let both: f64 = late.iter().map(|f| f64::from(f[0]) * f64::from(f[1])).sum();
            assert!(2. * both.abs() / energy(late) < 0.1);
            if source < SCENE_MIN_RATE {
                let out = click(&response, source, 3 * source as usize + 1024, 121);
                let audible = [BANDS[0], BANDS[1], BANDS[2]];
                let found = audible.map(|hz| falls_in(&band(&out, source, hz), source));
                eprintln!("played at {source} Hz, seconds for 60 dB at {audible:?} Hz: {found:.4?}");
                assert!(found.iter().all(|&t| (t - 2.).abs() <= 0.1));
            }
        }
    }

    /// Only what lies close to a frequency, where the neighbours of a band count least.
    fn near(frames: &[Frame], rate: u32, hz: f32) -> Vec<Frame> {
        (0..3).fold(frames.to_vec(), |out, _| {
            let turn = f64::from(TAU * hz / rate as f32);
            let alpha = turn.sin() / 10.;
            let [g, a, b] = [alpha, 2. * turn.cos(), alpha - 1.].map(|x| x / (1. + alpha));
            let mut past = [[0f64; 2]; 4];
            let next = |frame: &Frame| {
                let x = frame.map(f64::from);
                let y = [0, 1].map(|i| g * (x[i] - past[1][i]) + a * past[2][i] + b * past[3][i]);
                past = [x, past[0], y, past[2]];
                y.map(|y| y as f32)
            };
            out.iter().map(next).collect()
        })
    }

    #[test]
    fn each_band_falls_in_its_own_time_beside_a_slower_one() {
        let cases = [
            ("a stone chamber", [4.06, 3.2, 2.55, 1.42]),
            ("a hall", [2.9, 2.5, 1.9, 0.8]),
            ("a steep one", [3., 2., 1., 0.5]),
            ("a rising one", [0.6, 1., 1.6, 1.4]),
        ];
        for (name, times) in cases {
            let mut loudness = Vec::new();
            for source in [48000, 44100, 16000, 8000] {
                let response = Response::from_energy(&decay(times), &[], source, 6.).unwrap();
                for rate in if source < SCENE_MIN_RATE { vec![RATE, source] } else { vec![source] } {
                    let out = click(&response, rate, 6 * rate as usize, 512);
                    assert!(out.iter().flatten().all(|x| x.is_finite()));
                    let loud = 10. * (energy(&out) * f64::from(rate) / f64::from(RATE)).log10();
                    if rate >= SCENE_MIN_RATE {
                        loudness.push(loud);
                    }
                    let off = |only: fn(&[Frame], u32, f32) -> Vec<Frame>| -> Vec<f32> {
                        let heard = BANDS.iter().zip(times).filter(|(hz, _)| **hz < 0.45 * rate as f32);
                        heard.map(|(&hz, t)| falls_in(&only(&out, rate, hz), rate) / t * 100. - 100.).collect()
                    };
                    let (centre, whole) = (off(near), off(band));
                    eprintln!(
                        "{name}, {source} at {rate} Hz: {loud:.2} dB, % longer: {centre:.0?}, all around {whole:.0?}"
                    );
                    // So near to a tone the noise itself is uneven: a band alone is up to 11 % off.
                    assert!(centre.iter().all(|off| off.abs() < 15.), "{name} at {rate} Hz: {centre:?}");
                    assert!(whole.iter().all(|off| off.abs() < 40.), "{name} at {rate} Hz: {whole:?}");
                }
            }
            assert!(loudness.iter().all(|loud| (loud - loudness[0]).abs() < 0.2), "{name}: {loudness:?}");
        }
    }

    #[test]
    fn the_bands_together_are_even_and_each_filter_dies_away() {
        for rate in [SCENE_MIN_RATE, 44100, RATE] {
            let answers = [0, 1, 2, 3].map(|band| {
                let passes = passes(band, rate);
                let mut past = [[[0.; 1]; 2]; 5];
                let out: Vec<f32> = (0..rate / 5).map(|i| filter(&passes, &mut past, [f32::from(i == 0)])[0]).collect();
                let power = |part: &[f32]| part.iter().map(|x| x * x).sum::<f32>();
                assert!(power(&out[out.len() / 2..]) < 1e-9 * power(&out), "band {band} at {rate} Hz");
                out
            });
            let loud = [125., 177., 250., 354., 500., 1000., 2000., 4000., 5657., 8000.].map(|hz| {
                let power = answers.each_ref().map(|out| {
                    let turned = |(i, x): (usize, &f32)| {
                        let (s, c) = (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin_cos();
                        [s * f64::from(*x), c * f64::from(*x)]
                    };
                    let [s, c] = out.iter().enumerate().map(turned).fold([0.; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
                    s * s + c * c
                });
                10. * power.iter().sum::<f64>().log10()
            });
            eprintln!("the four bands together at {rate} Hz, dB: {loud:.2?}");
            assert!(loud.iter().all(|db| (-0.8..0.1).contains(db)), "{loud:?}");
        }
    }

    #[test]
    fn a_low_device_rate_does_not_move_the_top_band_down() {
        let mut table = SILENT;
        table.late[3].fill(200);
        let reference = Response::from_energy(&table, &[], 32000, 1.).unwrap();
        for rate in [8000, 16000] {
            let response = Response::from_energy(&table, &[], rate, 1.).unwrap();
            assert_eq!(response, reference);
            let out = click(&response, 48000, 48000, 479);
            let high = energy(&band(&out, 48000, 8000.));
            let middle = energy(&band(&out, 48000, 3600.));
            assert!(high > 2. * middle, "at {rate} Hz, high {high} middle {middle}");
        }
    }

    #[test]
    fn the_last_early_bin_turns_independently_of_the_tail() {
        for (i, right) in [Vec3::RIGHT, Vec3::BACK, Vec3::LEFT, Vec3::FORWARD].into_iter().enumerate() {
            let mut table = SILENT;
            table.early[1][19][i] = 230;
            table.late[1][0] = 230;
            table.from = [right.x, right.y, right.z].map(|v| (-127. * v) as i8);
            let response = Response::from_energy(&table, &[], RATE, 0.25).unwrap();
            let mut unit = Unit::new(&Place::Response(response), RATE);
            let mut input = [0.; 12000];
            input[0] = 1.;
            let mut out = [[0.; 2]; 12000];
            for side in [right, -right] {
                let basis = Basis::from_columns(side, Vec3::UP, side.cross(Vec3::UP));
                unit.listen(Listener { basis, ..Listener::default() }, RATE);
                unit.process(&input, &mut out);
                let ear = usize::from(side == right);
                let first = &out[9120 + 512..9600 + 512];
                let last = &out[9600 + 512..10017 + 512];
                assert!(energy(first) > 1e-4 && energy(last) > 1e-4);
                assert!(first.iter().all(|s| s[1 - ear].abs() < 1e-6));
                assert!(last.iter().all(|s| s[ear].abs() < 1e-6));
            }
        }
    }

    #[test]
    fn turning_does_not_change_the_power_of_a_diffuse_band() {
        fn check(table: &Energy, rate: u32) {
            let place = Place::Response(Response::from_energy(table, &[], rate, 0.2).unwrap());
            let mut input = [0.; 10240];
            input[0] = 1.;
            let powers = [0., 0.4, 1.1, 2.2, 3.7].map(|angle| {
                let mut unit = Unit::new(&place, rate);
                let basis = Basis::from_axis_angle(Vec3::UP, angle);
                unit.listen(Listener { basis, ..Default::default() }, rate);
                let mut out = [[0.; 2]; 10240];
                unit.process(&input, &mut out);
                energy(&out)
            });
            assert!(powers[0] > 0. && powers.iter().all(|p| (p / powers[0] - 1.).abs() < 1e-4), "{powers:?}");
        }
        let mut diffuse = SILENT;
        diffuse.early[0] = [[216; 4]; 20];
        check(&diffuse, RATE);
        // A single 125 Hz bin with equal opposing directions. Include a
        // rate where 10 ms is a fractional number of frames.
        let mut single = SILENT;
        single.early[0][17] = [216, 0, 216, 0];
        for rate in [48000, 44117] {
            check(&single, rate);
        }
    }

    #[test]
    fn reflected_sound_arrives_before_the_first_transform_and_turns_without_a_step() {
        let response = Response::from_energy(&SILENT, &[TAP], RATE, 0.05).unwrap();
        let mut unit = Unit::new(&Place::Response(response), RATE);
        let mut out = [[0.; 2]; 1536];
        unit.process(&[1.; 512], &mut out[..512]);
        assert_eq!(out[..240], [[0.; 2]; 240]);
        assert!(out[240][1] > 0.9999 && out[240][0] == 0.);
        let other_way = Listener { basis: Basis::FLIP_X, ..Default::default() };
        for part in out[512..].chunks_mut(31) {
            unit.listen(other_way, RATE);
            unit.process(&[1.; 31][..part.len()], part);
        }
        assert!(out[1024][0] > 0.9999 && out[1024][1] == 0.);
        let step = out[511..].windows(2).flat_map(|p| [0, 1].map(|i| (p[1][i] - p[0][i]).abs())).fold(0., f32::max);
        assert!(step <= 1.01 / 512., "step while turning {step}");
    }

    #[test]
    fn switching_recordings_has_no_step_on_a_steady_send() {
        use crate::{Air, Clip, Mixer, Player};
        let (mut c, mut mixer) = Mixer::new(RATE);
        let room = |frame| Some(Place::Response(Response::from_samples(&[frame], RATE).unwrap()));
        c.room(0, room([1., 0.])).unwrap();
        let clip = Clip::generated(RATE, vec![[0.125; 2]; 32000]).unwrap();
        let air = Air { rooms: [1., 0.], ..Default::default() };
        c.play(Player { air, ..Default::default() }, clip).unwrap();
        let mut out = vec![[0.; 2]; 25000];
        mixer.mix(&mut out[..12000]);
        c.room(0, room([0., 1.])).unwrap();
        for part in out[12000..].chunks_mut(441) {
            mixer.mix(part);
        }
        assert!(out[11999][0] > 0.18 && out[11999][1] == 0.125);
        assert!(out[24999][1] > 0.18 && out[24999][0] == 0.125);
        let step = out[11999..].windows(2).flat_map(|p| [0, 1].map(|i| (p[1][i] - p[0][i]).abs())).fold(0., f32::max);
        eprintln!("largest step changing responses {step:.7}");
        assert!(step < 0.0002);
    }

    #[test]
    fn listening_and_load_leave_the_network_bit_exact() {
        let mut network = reverb::Unit::new(&Reverb::CAVE, RATE);
        let mut unit = Unit::new(&Place::Network(Reverb::CAVE).limited(0.9), RATE);
        let mut input = [0.; 387];
        input[21] = 1.;
        for i in 0..128 {
            let listener =
                Listener { basis: if i < 64 { Basis::IDENTITY } else { Basis::FLIP_X }, ..Default::default() };
            unit.listen(listener, RATE);
            let (mut reference, mut out) = ([[0.; 2]; 387], [[0.; 2]; 387]);
            network.process(&input, &mut reference);
            unit.process(&input, &mut out);
            assert_eq!(out.map(|f| f.map(f32::to_bits)), reference.map(|f| f.map(f32::to_bits)));
            input.fill(0.);
        }
    }

    #[test]
    fn load_changes_only_the_next_room_and_cuts_inside_a_partition() {
        for rate in [44100, 48000] {
            let n = 2 * rate as usize;
            let mut samples = vec![[0.; 2]; n + 4000];
            samples[0] = [1., 0.];
            samples[n - 1] = [0., 1.];
            samples[n] = [-1., 0.];
            samples[n + 1] = [0., -1.];
            let full = Response::from_samples(&samples, rate).unwrap();
            let place = Place::Response(full.clone());
            assert_eq!(place.limited(0.5), place);
            let Place::Response(short) = place.limited(0.501) else { unreachable!() };
            assert!(short.limited() && !full.limited());
            assert_eq!(short.seconds(), 2.);
            assert!(Arc::ptr_eq(&short.parts, &full.parts));
            let out = click(&short, rate, n + 5000, 123);
            assert!((out[n + 511][1] - 0.25).abs() < 1e-5);
            assert!(energy(&out[n + 512..]) < 1e-12);
            let all = click(&full, rate, out.len(), 509);
            assert!(all[n + 512][0] < -0.2499 && all[n + 513][1] < -0.2499);
        }
    }

    #[test]
    fn bounded_worker_returns_prepared_parts_and_applies_load_before_building_them() {
        let table = decay([1., 1.5, 2., 2.5]);
        let a = Job::take().unwrap();
        let b = Job::take().unwrap();
        assert!(Response::prepare(table.clone(), vec![], RATE, 6., 0.).is_err());
        assert!(Response::prepare_samples(Arc::from([[1.; 2]]), RATE).is_err());
        drop((a, b));
        let rx = Response::prepare(table.clone(), vec![TAP], RATE, 6., 0.51).unwrap();
        let other = Response::prepare(table.clone(), vec![], RATE, 2.3, 0.5).unwrap();
        let limited = rx.recv().unwrap().unwrap();
        let full = other.recv().unwrap().unwrap();
        assert_eq!(limited.seconds(), 2.);
        assert!(limited.limited());
        assert!(!full.limited());
        assert_eq!(full.seconds(), 2.3);
        let two = Response::from_energy(&table, &[TAP], RATE, 2.).unwrap();
        assert!(limited.parts == two.parts);
        assert_eq!(click(&limited, RATE, 98000, 19), click(&two, RATE, 98000, 512));
        let bad = Response::prepare_samples(Arc::from([[f32::NAN; 2]]), RATE).unwrap();
        assert!(!bad.recv().unwrap().unwrap_err().fix.is_empty());
        // Nothing is trimmed, so the first echo keeps its distance from the dry sound.
        let mut late = vec![[0.; 2]; 600];
        late[480] = [1., 0.];
        let prepared = Response::prepare_samples(late.into(), RATE).unwrap().recv().unwrap().unwrap();
        assert!(click(&prepared, RATE, 2048, 512).iter().position(|frame| frame[0] > 0.4) == Some(512 + 480));
        let samples = Arc::from([[1., -0.5], [0.2, -0.2]]);
        let prepared = Response::prepare_samples(samples, RATE).unwrap().recv().unwrap().unwrap();
        assert_eq!(prepared, Response::from_samples(&[[1., -0.5], [0.2, -0.2]], RATE).unwrap());

        // Downsampling must keep the first pulse's leading lobe as well as the delayed ear's.
        let mut samples = vec![[0.; 2]; 482];
        samples[..2].fill([1., 0.]);
        samples[480..].fill([0., 1.]);
        let prepared = Response::prepare_samples(samples.into(), 96000).unwrap().recv().unwrap().unwrap();
        let out = click(&prepared, RATE, 1024, 73);
        let peak = out.iter().enumerate().max_by(|a, b| a.1[0].total_cmp(&b.1[0])).unwrap().0;
        assert!(peak > 512 && out[peak - 1][0] < -0.01, "{peak}");
        for (a, b) in out.iter().zip(&out[240..]) {
            assert!((a[0] - b[1]).abs() < 1e-6, "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_level_changes_the_wet_signal_once_and_reuses_the_filters() {
        let recorded = Response::from_samples(&[[1., -0.5]], RATE).unwrap();
        let traced = Response::from_energy(&decay([1.; 4]), &[TAP], RATE, 0.3).unwrap();
        for original in [recorded, traced] {
            for rate in [RATE, 44100] {
                let full = click(&original, rate, 18000, 217);
                assert!(energy(&full) > 0.);
                for level in [0., 0.5, 1., 4.] {
                    let adjusted = original.with_level(level).unwrap();
                    assert!(Arc::ptr_eq(&original.parts, &adjusted.parts));
                    assert_eq!(adjusted.with_level(1.).unwrap(), original);
                    let heard = click(&adjusted, rate, full.len(), 217);
                    for (x, y) in heard.iter().flatten().zip(full.iter().flatten()) {
                        assert_eq!(*x, y * level);
                    }
                }
            }
            for level in [-0.1, 4.01, f32::INFINITY, f32::NAN] {
                assert!(!original.with_level(level).unwrap_err().fix.is_empty());
            }
        }
    }

    #[test]
    fn a_live_level_change_keeps_the_delayed_return() {
        use crate::{Air, Clip, Mixer, Player};
        let mut recording = vec![[0.; 2]; 24001];
        recording[0] = [1.; 2];
        recording[24000] = [1.; 2];
        let response = Response::from_samples(&recording, RATE).unwrap();
        let air = Air { rooms: [1., 0.], ..Default::default() };
        for level in [0., 0.5, 1., 4.] {
            let (mut c, mut mixer) = Mixer::new(RATE);
            c.room(0, Some(Place::Response(response.clone()))).unwrap();
            let mut input = vec![[0.; 2]; 2048];
            input[1024] = [0.125; 2];
            c.play(Player { air, ..Default::default() }, Clip::generated(RATE, input).unwrap()).unwrap();
            let mut out = vec![[0.; 2]; 27000];
            mixer.mix(&mut out[..4800]);
            let adjusted = Some(Place::Response(response.with_level(level).unwrap()));
            c.room(0, adjusted.clone()).unwrap();
            c.room(0, adjusted).unwrap();
            for frames in out[4800..].chunks_mut(121) {
                mixer.mix(frames);
            }
            let dry = out.iter().position(|frame| frame[0] > 0.1).unwrap();
            let first = out[dry + 512][0];
            let last = out[dry + 512 + 24000][0];
            assert!(first > 0.01 && (last - first * level).abs() < 1e-6, "{level}: {first} -> {last}");
        }
    }

    #[test]
    fn changing_the_level_targets_the_last_accepted_room_during_a_fade() {
        use crate::{Air, Clip, Mixer, Player};
        let (mut c, mut mixer) = Mixer::new(RATE);
        let air = Air { rooms: [1., 0.], ..Default::default() };
        let clip = Clip::generated(RATE, vec![[0.125; 2]; 32000]).unwrap();
        c.play(Player { air, ..Default::default() }, clip).unwrap();
        c.room(0, Some(Place::Network(Reverb::HALL))).unwrap();
        mixer.mix(&mut [[0.; 2]; 2048]);
        let first = Response::from_samples(&[[0., 1.]], RATE).unwrap();
        c.room(0, Some(Place::Response(first))).unwrap();
        mixer.mix(&mut [[0.; 2]; 256]);
        let last = Response::from_samples(&[[1., 0.]], RATE).unwrap();
        c.room(0, Some(Place::Response(last.clone()))).unwrap();
        c.room(0, Some(Place::Response(last.with_level(0.5).unwrap()))).unwrap();
        let mut out = vec![[0.; 2]; 24000];
        mixer.mix(&mut out);
        let [left, right] = out[23999];
        assert!((left - 0.15625).abs() < 1e-6 && right == 0.125, "{left} {right}");
    }

    #[test]
    fn a_level_update_retries_after_a_full_queue_and_ramps_over_one_block() {
        use crate::{Air, Clip, Mixer, Player};
        let (mut c, mut mixer) = Mixer::new(RATE);
        let response = Response::from_samples(&[[1., 0.]], RATE).unwrap();
        let room = |level| Some(Place::Response(response.with_level(level).unwrap()));
        c.room(0, room(1.)).unwrap();
        let clip = Clip::generated(RATE, vec![[0.125; 2]; 16000]).unwrap();
        let air = Air { rooms: [1., 0.], ..Default::default() };
        c.play(Player { air, ..Default::default() }, clip).unwrap();
        mixer.mix(&mut [[0.; 2]; 2048]);
        assert!((0..10000).any(|_| c.stop(100).is_err()));
        assert!(c.room(0, room(0.)).is_err());
        let mut out = [[0.; 2]; 1024];
        mixer.mix(&mut out[..512]);
        let full = out[511][0] - 0.125;
        assert!(full > 0.05);
        c.room(0, room(0.)).unwrap();
        for frames in out.chunks_mut(73) {
            mixer.mix(frames);
        }
        for (i, frame) in out.iter().enumerate() {
            let wanted = 0.125 + full * (1. - (i.min(512) as f32 / 512.));
            assert!((frame[0] - wanted).abs() < 1e-6 && frame[1] == 0.125, "{i}: {frame:?} {wanted}");
        }
    }

    #[test]
    fn bad_recordings_tables_and_reflections_give_a_fix() {
        assert!(Response::prepare_samples(Arc::from([]), RATE).is_err());
        assert!(Response::prepare_samples(vec![[1.; 2]; 48001].into(), 8000).is_err());
        for rate in [0, 7999, 192001, u32::MAX] {
            assert!(Response::prepare_samples(Arc::from([[1.; 2]]), rate).is_err());
            assert!(Response::from_samples(&[[1.; 2]], rate).is_err());
            assert!(Response::from_energy(&SILENT, &[], rate, 1.).is_err());
        }
        for samples in [&[][..], &[[0.; 2]], &[[f32::NAN, 0.]], &[[0., f32::INFINITY]]] {
            assert!(!Response::from_samples(samples, RATE).unwrap_err().fix.is_empty());
        }
        for seconds in [f32::NAN, f32::INFINITY, -1., 0.] {
            assert!(Response::from_energy(&SILENT, &[], RATE, seconds).is_err());
        }
        let bad = [
            Bounce { delay: -1., ..TAP },
            Bounce { delay: f32::INFINITY, ..TAP },
            Bounce { gain: [f32::NAN; 4], ..TAP },
            Bounce { gain: [5.; 4], ..TAP },
            Bounce { from: Vec3::new(1., 1., 1.), ..TAP },
            Bounce { from: Vec3::new(f32::NAN, 0., 0.), ..TAP },
        ];
        for bounce in bad {
            assert!(!Response::from_energy(&SILENT, &[bounce], RATE, 1.).unwrap_err().fix.is_empty());
        }
        assert!(Response::from_energy(&SILENT, &[TAP; 25], RATE, 1.).is_err());
        let invalid = Energy { from: [127; 3], ..SILENT };
        assert!(Response::from_energy(&invalid, &[], RATE, 1.).is_err());
        assert!(Response::prepare(SILENT, vec![], RATE, 1., f32::NAN).is_err());
    }

    #[test]
    #[ignore = "release build, in a quiet turn"]
    fn response_cost() {
        use std::{hint::black_box, time::Instant};

        fn report(what: &str, mut us: Vec<f64>) -> f64 {
            us.sort_by(f64::total_cmp);
            let n = us.len();
            let median = us[n / 2];
            let max = us[n - 1];
            eprintln!(
                "{what} ({n}) in us: mean {:.2}, median {median:.2}, p99 {:.2}, max {max:.2} ({:.2}x median)",
                us.iter().sum::<f64>() / n as f64,
                us[n * 99 / 100],
                max / median
            );
            median
        }

        fn report_blocks(what: &str, costs: Vec<f64>) {
            // Warm-up ended on a whole eight-block cycle. Keep the raw peak
            // and its position as well as the distribution at each phase.
            let worst = costs.iter().enumerate().max_by(|(_, a), (_, b)| a.total_cmp(b)).unwrap().0;
            let phases: [[f64; 3]; 8] = std::array::from_fn(|i| {
                let mut us: Vec<_> = costs.iter().skip(i).step_by(8).copied().collect();
                us.sort_by(f64::total_cmp);
                let n = us.len();
                [us[n / 2], us[n * 99 / 100], us[n - 1]]
            });
            let median = report(what, costs);
            let typical = phases.map(|p| p[0]);
            let highest = typical.into_iter().fold(0., f64::max);
            eprintln!("phase costs in us (0 forward, 1–5 sums, 6 left, 7 right)");
            eprintln!("medians {typical:.2?}, highest {:.2}x block median", highest / median);
            eprintln!("p99     {:.2?}", phases.map(|p| p[1]));
            eprintln!("maxima  {:.2?}, raw peak at block {worst}, phase {}", phases.map(|p| p[2]), worst % 8);
        }

        let input: [f32; 512] = std::array::from_fn(|i| ((i * 71 % 257) as f32 - 128.) / 512.);
        let mut output = [[0.; 2]; 512];
        let mut table = decay([5.7, 5.2, 4.9, 4.3]);
        let taps: Vec<_> = (0..24)
            .map(|i| Bounce {
                delay: 0.003 + i as f32 * 0.008,
                gain: [0.08, 0.06, 0.04, 0.03],
                from: if i % 2 == 0 { Vec3::RIGHT } else { Vec3::LEFT },
            })
            .collect();
        for seconds in [2, 6] {
            let mut workers = Vec::new();
            let mut last = None;
            for i in 0..=12 {
                table.early[1][3][2] = 190 + i;
                let start = Instant::now();
                let rx = Response::prepare(table.clone(), taps.clone(), RATE, seconds as f32, 0.).unwrap();
                let response = rx.recv().unwrap().unwrap();
                let us = start.elapsed().as_secs_f64() * 1e6;
                if i == 0 {
                    eprintln!("{seconds} s first worker including spawn and delivery {us:.2} us");
                } else {
                    workers.push(us);
                }
                last = Some(response);
            }
            report(&format!("{seconds} s worker including spawn and delivery"), workers);
            let scene = last.unwrap();
            let mut diffuse = scene.clone();
            diffuse.early = Arc::default();
            let frames: Arc<[Frame]> =
                (0..seconds * RATE as usize).map(|i| [input[i % 512], input[(i * 13 + 17) % 512]]).collect();
            let mut workers = Vec::new();
            let mut last = None;
            for _ in 0..12 {
                let recording = frames.clone();
                let start = Instant::now();
                let response =
                    std::thread::spawn(move || Response::from_samples(&recording, RATE)).join().unwrap().unwrap();
                workers.push(start.elapsed().as_secs_f64() * 1e6);
                last = Some(response);
            }
            report(&format!("{seconds} s recording including spawn and join"), workers);
            let replaced = scene.clone();
            let cases = [
                ("four directions + 24 taps", scene),
                ("four directions", diffuse),
                ("stereo recording", last.unwrap()),
            ];
            for (name, response) in &cases {
                let mut unit = Unit::new(&Place::Response(response.clone()), RATE);
                let mut costs = Vec::with_capacity(1200);
                // Fill both rings before taking any samples.
                for _ in 0..640 {
                    unit.process(black_box(&input), black_box(&mut output));
                }
                for _ in 0..1200 {
                    let start = Instant::now();
                    unit.listen(black_box(Listener::default()), RATE);
                    unit.process(black_box(&input), &mut output);
                    black_box(&output);
                    costs.push(start.elapsed().as_secs_f64() * 1e6);
                }
                report_blocks(&format!("{seconds} s, {name}, 512 frames"), costs);
            }

            // Replace the response at each phase of the late part, with a
            // whole fade in between. Small device blocks do the same work in
            // one of several callbacks, so compare their peaks with their time.
            for size in [64, 128, 512] {
                let mut unit = Unit::new(&Place::Response(replaced.clone()), RATE);
                let mut steady = Vec::new();
                for _ in 0..4 * RATE as usize / size {
                    let start = Instant::now();
                    unit.process(black_box(&input[..size]), black_box(&mut output[..size]));
                    steady.push(start.elapsed().as_secs_f64() * 1e6);
                }
                let (mut c, mut mixer) = crate::Mixer::new(RATE);
                let (mut calls, mut fades) = (Vec::new(), Vec::new());
                for i in 0..80 {
                    let place = Some(Place::Response(replaced.for_room()));
                    let start = Instant::now();
                    c.room(0, place).unwrap();
                    calls.push(start.elapsed().as_secs_f64() * 1e6);
                    for block in 0..(25 + i % 8) * 512 / size {
                        let start = Instant::now();
                        mixer.mix(black_box(&mut output[..size]));
                        if i > 0 && block < 16 * 512 / size {
                            fades.push(start.elapsed().as_secs_f64() * 1e6);
                        }
                    }
                }
                eprintln!("{size} frames last {:.0} us", size as f64 * 1e6 / f64::from(RATE));
                report(&format!("{seconds} s, steady, {size} frames"), steady);
                report(&format!("{seconds} s, mixer during a replacement, {size} frames"), fades);
                report(&format!("{seconds} s, Controller::room before {size} frames"), calls);
            }
        }
    }
}
