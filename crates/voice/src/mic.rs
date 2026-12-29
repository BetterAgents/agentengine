use crate::{Mic, RATE};
use agentengine_core::{Fault, Result, math::real};
use cpal::{
    Device, Error, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use sonora_agc2::biquad_filter::{BiquadFilter, BiquadFilterConfig};
use std::{
    f32::consts::TAU,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

// Keep the fraction of a source frame across reads. Every input frame adds
// RATE units of time, every output frame uses rate, even across ring wraps.
pub(crate) struct Resample {
    pub rate: u32,
    time: u32,
    previous: f32,
    current: f32,
    started: bool,
    low_pass: Option<[BiquadFilter; 2]>,
}

impl Resample {
    pub fn new(rate: u32) -> Result<Self> {
        if !(1..=768_000).contains(&rate) {
            return Err(Fault::new(format!("invalid audio rate {rate} Hz")).fix("use a rate from 1 to 768000 Hz"));
        }
        // Above 48 kHz, remove frequencies that would fold back into the
        // speech band when skipping source frames. Fourth-order Butterworth.
        let low_pass = (rate > RATE).then(|| {
            let (sin, cos) = (TAU * 16_000. / rate as f32).sin_cos();
            [0.5411961, 1.306563].map(|q| {
                let alpha = sin / (2. * q);
                let b = 0.5 * (1. - cos) / (1. + alpha);
                BiquadFilter::new(BiquadFilterConfig {
                    b: [b, 2. * b, b],
                    a: [-2. * cos / (1. + alpha), (1. - alpha) / (1. + alpha)],
                })
            })
        });
        Ok(Self { rate, time: 0, previous: 0., current: 0., started: false, low_pass })
    }

    pub fn needed(&self, count: usize) -> usize {
        (count * self.rate as usize).saturating_sub(self.time as usize).div_ceil(RATE as usize)
    }

    pub(crate) fn reset(&mut self) {
        self.time = 0;
        self.previous = 0.;
        self.current = 0.;
        self.started = false;
        if let Some(stages) = &mut self.low_pass {
            for stage in stages {
                stage.reset();
            }
        }
    }

    pub fn read(&mut self, out: &mut [f32], mut next: impl FnMut() -> Option<f32>) -> usize {
        for (i, dest) in out.iter_mut().enumerate() {
            while self.time < self.rate {
                let Some(value) = next() else { return i };
                let mut value = if value.is_finite() { value.clamp(-1., 1.) } else { 0. };
                if let Some(stages) = &mut self.low_pass {
                    for stage in stages {
                        stage.process_in_place(std::slice::from_mut(&mut value));
                    }
                    value = value.clamp(-1., 1.);
                }
                self.previous = if self.started { self.current } else { value };
                self.current = value;
                self.started = true;
                self.time += RATE;
            }
            self.time -= self.rate;
            *dest = self.current + (self.previous - self.current) * (self.time as f32 / RATE as f32);
        }
        out.len()
    }
}

/// A finite WAV source. After its last frame, reads return zero samples.
pub struct File {
    frames: std::vec::IntoIter<f32>,
    convert: Resample,
}

fn bad_wav() -> Fault {
    Fault::new("invalid or unsupported microphone WAV")
        .fix("use a mono or stereo RIFF WAV with 8, 16, 24 or 32 bit PCM or 32 bit floats")
}

impl File {
    /// Read a RIFF WAV from memory. Mix stereo to mono and convert to [`RATE`] on demand.
    pub fn wav(bytes: &[u8]) -> Result<Self> {
        let (header, mut chunks) = bytes.split_first_chunk::<12>().ok_or_else(bad_wav)?;
        let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" || size != bytes.len() - 8 {
            return Err(bad_wav());
        }
        let mut format = None;
        let mut samples = None;
        while !chunks.is_empty() {
            let (header, rest) = chunks.split_first_chunk::<8>().ok_or_else(bad_wav)?;
            let len = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
            let (data, next) = rest.split_at_checked(len).ok_or_else(bad_wav)?;
            // Some writers omit the last pad byte. Between chunks it is required.
            chunks = if next.is_empty() { next } else { &next[len & 1..] };
            match &header[..4] {
                b"fmt " if format.is_none() && data.len() >= 16 => format = Some(data),
                b"data" if samples.is_none() => samples = Some(data),
                b"fmt " | b"data" => return Err(bad_wav()),
                _ => (),
            }
        }
        let fmt = format.ok_or_else(bad_wav)?;
        let data = samples.ok_or_else(bad_wav)?;
        let mut kind = u16::from_le_bytes([fmt[0], fmt[1]]);
        // WAVE_FORMAT_EXTENSIBLE stores PCM or IEEE float in the subformat GUID.
        if kind == 0xfffe {
            let subtype = fmt.get(24..40).ok_or_else(bad_wav)?;
            if u16::from_le_bytes([fmt[16], fmt[17]]) != 22
                || u16::from_le_bytes([fmt[18], fmt[19]]) > u16::from_le_bytes([fmt[14], fmt[15]])
                || subtype[2..] != [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]
            {
                return Err(bad_wav());
            }
            kind = u16::from_le_bytes([subtype[0], subtype[1]]);
        }
        let channels = u16::from_le_bytes([fmt[2], fmt[3]]) as usize;
        let rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
        let convert = Resample::new(rate)?;
        let bytes_per_second = u32::from_le_bytes(fmt[8..12].try_into().unwrap());
        let stride = u16::from_le_bytes([fmt[12], fmt[13]]) as usize;
        let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
        let width = bits as usize / 8;
        if !matches!(channels, 1 | 2)
            || !matches!((kind, bits), (1, 8 | 16 | 24 | 32) | (3, 32))
            || stride != channels * width
            || bytes_per_second != rate * stride as u32
            || data.is_empty()
            || !data.len().is_multiple_of(stride)
        {
            return Err(bad_wav());
        }
        let mut frames = Vec::with_capacity(data.len() / stride);
        for frame in data.chunks_exact(stride) {
            let mut sum = 0.;
            for s in frame.chunks_exact(width) {
                let value = match (kind, s) {
                    (1, [x]) => (*x as f32 - 128.) / 128.,
                    (1, [a, b]) => i16::from_le_bytes([*a, *b]) as f32 / 32768.,
                    (1, [a, b, c]) => i32::from_le_bytes([0, *a, *b, *c]) as f32 / 2147483648.,
                    (1, [a, b, c, d]) => i32::from_le_bytes([*a, *b, *c, *d]) as f32 / 2147483648.,
                    (3, [a, b, c, d]) => f32::from_le_bytes([*a, *b, *c, *d]),
                    _ => return Err(bad_wav()),
                };
                if !value.is_finite() {
                    return Err(bad_wav());
                }
                sum += value.clamp(-1., 1.);
            }
            frames.push(sum / channels as f32);
        }
        Ok(Self { frames: frames.into_iter(), convert })
    }
}

impl Mic for File {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        Ok(self.convert.read(mono, || self.frames.next()))
    }

    fn device(&self) -> &str {
        "WAV"
    }
}

/// A continuous sine wave, for testing a voice line without a device.
pub struct Tone {
    step: f32,
    phase: f32,
    amplitude: f32,
}

impl Tone {
    /// Set the frequency in Hz and the peak level from 0 to 1.
    pub fn new(hz: f32, amplitude: f32) -> Result<Self> {
        if !(hz > 0. && hz < RATE as f32 / 2.) || !(0. ..=1.).contains(&amplitude) {
            return Err(Fault::new("invalid test tone").fix("use 0 < Hz < 24000 and amplitude from 0 to 1"));
        }
        Ok(Self { step: TAU * hz / RATE as f32, phase: 0., amplitude })
    }
}

impl Mic for Tone {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        for v in &mut *mono {
            // Splitting a read can select a different vectorized system sine.
            // Use the same scalar result for every size of recording buffer.
            *v = real::sinf(self.phase) * self.amplitude;
            self.phase = (self.phase + self.step) % TAU;
        }
        Ok(mono.len())
    }

    fn device(&self) -> &str {
        "tone"
    }
}

// Discovery and opening can block on a system service. Hand back a stopped
// stream. Only the still-authorized reader may start it, never the opener.
type Opening = Receiver<Result<Input, Error>>;

const XRUN: u8 = 1;
const DISCONNECTED: u8 = 2;
const DENIED: u8 = 3;

/// Windows has no kind of its own for a refusal, and the words are in the language of the computer.
fn kind(error: &Error) -> ErrorKind {
    // E_ACCESSDENIED and ERROR_ACCESS_DENIED, as an error of the system is printed. Elsewhere 5 is another error.
    let refused = error.message().is_some_and(|text| {
        text.ends_with("(os error -2147024891)") || cfg!(windows) && text.ends_with("(os error 5)")
    });
    if refused { ErrorKind::PermissionDenied } else { error.kind() }
}

fn stream_error(flag: &AtomicU8, kind: ErrorKind) {
    // A later disconnection must not turn a refusal into an automatic retry.
    let status = match kind {
        ErrorKind::RealtimeDenied => return,
        ErrorKind::Xrun => XRUN,
        ErrorKind::PermissionDenied => DENIED,
        _ => DISCONNECTED,
    };
    flag.fetch_max(status, Ordering::Release);
}

type ReadBlock = Box<dyn FnMut(&mut [f32], bool) -> (usize, bool) + Send>;

struct Input {
    name: String,
    id: String,
    play: Box<dyn Fn() -> Result<(), Error> + Send>,
    read: ReadBlock,
}

enum DeviceState {
    Off,
    Opening(Opening),
    Live(Input, Instant),
    Retry(Instant),
    Denied,
}

/// A live microphone. Construction and device selection are inert. The first
/// [`Mic::read`] requests the input, so call it only after local consent.
pub struct Cpal {
    selected: Option<String>,
    name: String,
    state: DeviceState,
    // A permission refusal belongs to the source. Either setup or the
    // stream can report it even as close() drops the receiver or device.
    status: Arc<AtomicU8>,
}

impl Default for Cpal {
    /// Use the system's default input each time the microphone is opened.
    fn default() -> Self {
        Self { selected: None, name: "default microphone".into(), state: DeviceState::Off, status: Arc::default() }
    }
}

impl Cpal {
    /// Use just this input. An unavailable device never falls back to another.
    pub fn named(name: impl Into<String>) -> Self {
        let name = name.into();
        Self { selected: Some(name.clone()), name, state: DeviceState::Off, status: Arc::default() }
    }

    /// Enumerate inputs without starting a stream. Identical names include
    /// local device IDs so the player can select them individually.
    pub fn devices() -> Result<Vec<String>> {
        let list = devices().map_err(|e| device_fault("microphones", e))?;
        Ok(list.iter().map(|d| d.label(&list).to_owned()).collect())
    }

    fn read_block_with(
        &mut self,
        mono: &mut [f32],
        missed: bool,
        open: impl FnOnce(&Self) -> Result<Option<Opening>>,
    ) -> Result<(usize, bool)> {
        if mono.is_empty() {
            return Ok((0, false));
        }
        let stalled = missed && matches!(self.state, DeviceState::Live(..));
        match self.state {
            DeviceState::Denied => return Ok((0, false)),
            DeviceState::Retry(next) if Instant::now() < next => return Ok((0, false)),
            DeviceState::Off | DeviceState::Retry(_) => {
                // Forget a previous stream's overrun or disconnect only.
                if self.status.try_update(Ordering::AcqRel, Ordering::Acquire, |s| (s != DENIED).then_some(0)).is_err()
                {
                    return Err(self.failed(ErrorKind::PermissionDenied.into()));
                }
                let Some(pending) = open(self).inspect_err(|_| {
                    self.state = DeviceState::Retry(Instant::now() + Duration::from_secs(1));
                })?
                else {
                    return Ok((0, false));
                };
                self.state = DeviceState::Opening(pending);
            }
            _ => {}
        }
        if let DeviceState::Opening(pending) = &self.state {
            let input = match pending.try_recv() {
                Err(TryRecvError::Empty) => return Ok((0, false)),
                Err(TryRecvError::Disconnected) => return Err(self.failed(ErrorKind::HostUnavailable.into())),
                Ok(Err(e)) => return Err(self.failed(e)),
                Ok(Ok(input)) => input,
            };
            self.name.clone_from(&input.name);
            if self.status.load(Ordering::Acquire) == DENIED {
                return Err(self.failed(ErrorKind::PermissionDenied.into()));
            }
            if self.selected.is_some() {
                // Keep the exact device on a reconnect even if another one
                // with the same display name has since appeared.
                self.selected = Some(input.id.clone());
            }
            (input.play)().map_err(|e| self.failed(e))?;
            self.state = DeviceState::Live(input, Instant::now());
        }
        let DeviceState::Live(input, last) = &mut self.state else { return Ok((0, false)) };
        // A driver overrun also breaks continuity. Acknowledge only that
        // event, never a concurrent disconnection or permission revocation.
        let missed = match self.status.compare_exchange(XRUN, 0, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => true,
            Err(0) => stalled,
            Err(DENIED) => return Err(self.failed(ErrorKind::PermissionDenied.into())),
            Err(_) => return Err(self.failed(ErrorKind::DeviceNotAvailable.into())),
        };
        let (count, dropped) = (input.read)(mono, missed);
        // Do not mistake repeated overruns for working capture. A worker
        // returning from a stall gets a fresh interval after the flush.
        if count != 0 || (stalled && dropped) {
            *last = Instant::now();
        } else if last.elapsed() >= Duration::from_secs(1) {
            if dropped {
                return Err(
                    self.failed(Error::with_message(ErrorKind::Xrun, "input keeps overrunning the capture buffer"))
                );
            }
            return Err(self.failed(ErrorKind::DeviceNotAvailable.into()));
        }
        Ok((count, missed || dropped))
    }

    fn failed(&mut self, error: Error) -> Fault {
        self.state = if kind(&error) == ErrorKind::PermissionDenied {
            DeviceState::Denied
        } else {
            DeviceState::Retry(Instant::now() + Duration::from_secs(1))
        };
        device_fault(&self.name, error)
    }
}

impl Mic for Cpal {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        self.read_block(mono, false).map(|(n, _)| n)
    }

    fn read_block(&mut self, mono: &mut [f32], missed: bool) -> Result<(usize, bool)> {
        self.read_block_with(mono, missed, begin)
    }

    fn device(&self) -> &str {
        &self.name
    }

    fn close(&mut self) {
        if matches!(self.state, DeviceState::Opening(_) | DeviceState::Live(..)) {
            self.state = DeviceState::Off;
        }
    }
}

fn device_fault(name: &str, error: Error) -> Fault {
    let fix = match kind(&error) {
        ErrorKind::PermissionDenied => crate::right::CHANGE,
        ErrorKind::DeviceBusy => "close other programs using the microphone or choose another input",
        ErrorKind::Xrun => "reduce the microphone buffer size or choose another input",
        ErrorKind::UnsupportedConfig => "select a microphone with an uncompressed PCM input format",
        _ => "reconnect the microphone or choose an available input",
    };
    Fault::new(format!("cannot capture from {name}: {error}")).fix(fix)
}

// A platform permission request can outlive both a press and the Cpal
// itself. Let the opener own this slot until it returns, including when
// close() drops the receiver and a new microphone has been installed.
struct Setup(&'static AtomicBool);

impl Setup {
    fn start(busy: &'static AtomicBool, open: impl FnOnce(Self) -> Result<Opening>) -> Result<Option<Opening>> {
        if busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return Ok(None);
        }
        open(Self(busy)).map(Some)
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn prepare(failed: &AtomicU8, open: impl FnOnce() -> Result<Input, Error>) -> Result<Input, Error> {
    // Check again after claiming the setup slot. A cancelled prompt may
    // have finished between the reader's check and this attempt.
    if failed.load(Ordering::Acquire) == DENIED {
        return Err(ErrorKind::PermissionDenied.into());
    }
    open().inspect_err(|e| stream_error(failed, kind(e)))
}

fn begin(mic: &Cpal) -> Result<Option<Opening>> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    Setup::start(&BUSY, |slot| {
        let name = mic.selected.clone();
        let failed = mic.status.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("open microphone".into())
            .spawn(move || {
                let _slot = slot;
                let _ = tx.send(prepare(&failed, || open_input(name.as_deref(), failed.clone())));
            })
            .map_err(|e| {
                Fault::new(format!("cannot start microphone setup: {e}"))
                    .fix("free system resources and re-enable voice")
            })?;
        Ok(rx)
    })
}

#[derive(Debug)]
struct Choice<D = Device> {
    name: String,
    id: String,
    device: D,
}

impl Choice {
    fn new(device: Device) -> Result<Self, Error> {
        let name = device.description()?.name().to_owned();
        let id = format!("{name} ({})", device.id()?);
        Ok(Self { name, id, device })
    }
}

impl<D> Choice<D> {
    fn label(&self, list: &[Self]) -> &str {
        if list.iter().filter(|d| d.name == self.name).nth(1).is_some() { &self.id } else { &self.name }
    }

    fn select(mut list: Vec<Self>, name: &str) -> Result<Self, Error> {
        // A saved ID stays valid if a duplicate name becomes unique again.
        let index = list
            .iter()
            .position(|d| d.id == name)
            .or_else(|| list.iter().position(|d| d.label(&list) == name))
            .ok_or_else(|| {
                let hint = agentengine_core::closest(name, list.iter().map(|d| d.label(&list)));
                Error::with_message(ErrorKind::DeviceNotAvailable, format!("no unique input named `{name}` {hint}"))
            })?;
        Ok(list.swap_remove(index))
    }
}

fn devices() -> Result<Vec<Choice>, Error> {
    let mut available = Vec::new();
    let mut failure = None;
    for device in cpal::default_host().input_devices()? {
        match Choice::new(device) {
            Ok(choice) => available.push(choice),
            Err(error) => failure = Some(error),
        }
    }
    if available.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    Ok(available)
}

fn open_input(selected: Option<&str>, failed: Arc<AtomicU8>) -> Result<Input, Error> {
    let choice = if let Some(name) = selected {
        Choice::select(devices()?, name)?
    } else {
        let device = cpal::default_host().default_input_device().ok_or(ErrorKind::DeviceNotAvailable)?;
        Choice::new(device)?
    };
    let config = choice.device.default_input_config()?;
    let build = match config.sample_format() {
        SampleFormat::F32 => stream::<f32>,
        SampleFormat::F64 => stream::<f64>,
        SampleFormat::I8 => stream::<i8>,
        SampleFormat::I16 => stream::<i16>,
        SampleFormat::I24 => stream::<cpal::I24>,
        SampleFormat::I32 => stream::<i32>,
        SampleFormat::I64 => stream::<i64>,
        SampleFormat::U8 => stream::<u8>,
        SampleFormat::U16 => stream::<u16>,
        SampleFormat::U24 => stream::<cpal::U24>,
        SampleFormat::U32 => stream::<u32>,
        SampleFormat::U64 => stream::<u64>,
        _ => return Err(ErrorKind::UnsupportedConfig.into()),
    };
    build(choice, config.into(), failed)
}

// The data callback only copies complete, interleaved frames. Ring capacity
// and all reads are multiples of channels. Signal any loss to the reader.
fn write<T: Copy>(ring: &mut Producer<T>, data: &[T], channels: usize) -> bool {
    let end = data.len() - data.len() % channels;
    let (_, dropped) = ring.push_partial_slice(&data[..end]);
    !dropped.is_empty()
}

fn stream<T>(choice: Choice, config: StreamConfig, failed: Arc<AtomicU8>) -> Result<Input, Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    if !(1..=64).contains(&channels) {
        return Err(ErrorKind::UnsupportedConfig.into());
    }
    let convert = Resample::new(config.sample_rate).map_err(|_| ErrorKind::UnsupportedConfig)?;
    let (mut record, read) = buffer(channels, convert);
    let stream = choice.device.build_input_stream(
        config,
        move |data: &[T], _| record(data),
        move |error| stream_error(&failed, kind(&error)),
        Some(Duration::from_secs(2)),
    )?;
    Ok(Input { name: choice.name, id: choice.id, play: Box::new(move || stream.play()), read })
}

// The input and worker clocks are independent. Measure the low point of
// the queue over two seconds so a burst of callbacks cannot speed up a
// single block. Keep just over one worker step in hand for a late callback.
struct InputClock {
    nominal: u32,
    low: usize,
    blocks: u32,
}

impl InputClock {
    fn new(nominal: u32) -> Self {
        Self { nominal, low: usize::MAX, blocks: 0 }
    }

    fn observe(&mut self, remaining: usize, rate: &mut Resample) {
        self.low = self.low.min(remaining);
        self.blocks += 1;
        if self.blocks == 200 {
            // Pay back the error over four seconds, at most 0.2% faster
            // or slower. Keep the interpolation phase across corrections.
            let target = self.nominal as i32 * 12 / 1000;
            let limit = self.nominal as i32 / 500;
            let offset = ((self.low as i32 - target) / 4).clamp(-limit, limit);
            rate.rate = self.nominal.saturating_add_signed(offset);
            *self = Self::new(self.nominal);
        }
    }
}

fn buffer<T>(channels: usize, mut rate: Resample) -> (impl FnMut(&[T]), ReadBlock)
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    // Keep the clock reserve and up to one step of callback phase error
    // in addition to a full callback, including large high-rate buffers.
    let mut clock = InputClock::new(rate.rate);
    let hz = rate.rate as usize;
    let capacity = (hz.div_ceil(10).max(1024) + 3 * hz.div_ceil(100)) * channels;
    let (mut send, mut ring) = RingBuffer::new(capacity);
    let overrun = Arc::new(AtomicBool::new(false));
    let lost = overrun.clone();
    let record = move |data: &[T]| {
        if write(&mut send, data, channels) {
            lost.store(true, Ordering::Release);
        }
    };
    let receive = move |out: &mut [f32], missed: bool| {
        // Keep a partial capture block for the next read. Padding a gap
        // here would split every callback that straddles two worker steps.
        let queued = ring.slots() / channels;
        let needed = rate.needed(out.len().min(crate::clean::BLOCK));
        let count = if queued >= needed && !missed && !overrun.load(Ordering::Acquire) {
            read(&mut ring, channels, &mut rate, out)
        } else {
            0
        };
        // Check again after copying. If the callback dropped any frames
        // there is no safe way to date what remains in the ring. Resume
        // with the next callback and forget the filter's last sample.
        let lost = overrun.load(Ordering::Acquire);
        if missed || lost {
            overrun.store(false, Ordering::Release);
            let queued = ring.slots();
            if let Ok(pending) = ring.read_chunk(queued) {
                pending.commit_all();
            }
            rate.reset();
            rate.rate = clock.nominal;
            clock = InputClock::new(clock.nominal);
            // A late worker alone is no sign of life from a silent device.
            return (0, lost || queued != 0);
        }
        if out.len() == crate::clean::BLOCK && count == out.len() {
            clock.observe(queued - needed, &mut rate);
        }
        (count, false)
    };
    (record, Box::new(receive))
}

// Conversion and averaging happen on the worker, never in the callback.
fn read<T>(ring: &mut Consumer<T>, channels: usize, rate: &mut Resample, mono: &mut [f32]) -> usize
where
    T: SizedSample,
    f32: FromSample<T>,
{
    // Publish the read position once, after the last complete input frame.
    let Ok(chunk) = ring.read_chunk(ring.slots()) else { return 0 };
    let mut samples = chunk.into_iter();
    rate.read(mono, || {
        if samples.len() < channels {
            return None;
        }
        let sum = samples.by_ref().take(channels).map(f32::from_sample).sum::<f32>();
        Some(sum / channels as f32)
    })
}

#[cfg(test)]
pub(crate) mod tests;
