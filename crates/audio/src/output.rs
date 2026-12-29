use crate::{Frame, Mixer};
use cpal::{
    Device, DeviceId, FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Call advance from presentation. A live device advances on its own clock.
/// Without one, the same frame budget advances playback silently.
pub trait Output {
    fn rate(&self) -> u32;
    fn advance(&mut self, frames: usize);
}
pub struct Silent(pub Mixer);
impl Output for Silent {
    fn rate(&self) -> u32 {
        self.0.rate
    }
    fn advance(&mut self, frames: usize) {
        discard(&mut self.0, frames)
    }
}
fn discard(m: &mut Mixer, mut frames: usize) {
    let mut samples = [[0.; 2]; 512];
    while frames > 0 {
        let n = frames.min(samples.len());
        m.mix(&mut samples[..n]);
        frames -= n;
    }
}

pub struct Offline {
    mixer: Mixer,
    pub frames: Vec<Frame>,
}
impl Offline {
    pub fn new(mixer: Mixer) -> Self {
        Self { mixer, frames: Vec::new() }
    }
}
impl Output for Offline {
    fn rate(&self) -> u32 {
        self.mixer.rate
    }
    fn advance(&mut self, frames: usize) {
        let n = self.frames.len();
        self.frames.resize(n + frames, [0.; 2]);
        self.mixer.offline(&mut self.frames[n..]);
    }
}

// The callback borrows ownership for the lifetime of a device. Even if
// stream creation fails, dropping the closure sends the transport back.
struct Loan {
    mixer: Option<Mixer>,
    back: Producer<Mixer>,
}
impl Drop for Loan {
    fn drop(&mut self) {
        if let Some(mut mixer) = self.mixer.take() {
            mixer.leave_device();
            let _ = self.back.push(mixer);
        }
    }
}
impl Loan {
    fn write<T: SizedSample + FromSample<f32>>(&mut self, samples: &mut [T], channels: usize) {
        let Some(mixer) = &mut self.mixer else { return };
        let start = Instant::now();
        let mut scratch = [[0.; 2]; 512];
        let mut remaining = samples.len() / channels;
        for block in samples.chunks_mut(channels * 512) {
            let n = block.len() / channels;
            mixer.mix_part(&mut scratch[..n], remaining);
            remaining -= n;
            for (out, &[l, r]) in block.chunks_exact_mut(channels).zip(scratch.iter()) {
                if channels == 1 {
                    out[0] = T::from_sample(((l + r) * 0.5).clamp(-1., 1.));
                } else {
                    out[0] = T::from_sample(l.clamp(-1., 1.));
                    out[1] = T::from_sample(r.clamp(-1., 1.));
                    out[2..].fill(T::EQUILIBRIUM);
                }
            }
        }
        mixer.measured(samples.len() / channels, start.elapsed().as_secs_f32());
    }
}

/// The sound device of the computer. Tests of a game should use [`Silent`] or [`Offline`] instead.
pub struct Cpal {
    local: Option<Mixer>,
    // Drop the stream (and its loan) while the receiving end is still
    // alive, so destruction of the transport stays with presentation.
    stream: Option<Stream>,
    receiver: Option<Consumer<Mixer>>,
    signature: Option<(DeviceId, SupportedStreamConfig)>,
    rate: u32,
    failed: Arc<AtomicBool>,
    next: Instant,
    silent: bool,
}
impl Cpal {
    pub fn new(mixer: Mixer) -> Self {
        let mut this = Self {
            rate: mixer.rate,
            local: Some(mixer),
            receiver: None,
            stream: None,
            signature: None,
            failed: Arc::default(),
            next: Instant::now(),
            silent: cfg!(test),
        };
        this.advance(0);
        this
    }
    pub fn connected(&self) -> bool {
        self.stream.is_some()
    }
    fn reclaim(&mut self) {
        if let Some(rx) = &mut self.receiver
            && let Ok(mixer) = rx.pop()
        {
            self.local = Some(mixer);
            self.receiver = None;
        }
    }
    fn refresh(&mut self, failed: bool, before: impl FnOnce()) {
        self.next = Instant::now() + Duration::from_secs(2);
        let device = cpal::default_host().default_output_device();
        let signature = device.as_ref().and_then(|d| Some((d.id().ok()?, d.default_output_config().ok()?)));
        if !replacing(self.signature.as_ref(), signature.as_ref(), failed, before) {
            return;
        }
        self.stream = None;
        self.signature = None;
        self.reclaim();
        let (Some(device), Some((id, config))) = (device, signature) else {
            return;
        };
        let Some(mut mixer) = self.local.take() else {
            return;
        };
        let (back, rx) = RingBuffer::new(1);
        self.receiver = Some(rx);
        self.rate = config.sample_rate();
        mixer.rate = self.rate;
        let loan = Loan { mixer: Some(mixer), back };
        self.failed = Arc::default();
        let error = self.failed.clone();
        let stream = match config.sample_format() {
            SampleFormat::F32 => open::<f32>(&device, config.into(), loan, error),
            SampleFormat::I16 => open::<i16>(&device, config.into(), loan, error),
            SampleFormat::U16 => open::<u16>(&device, config.into(), loan, error),
            SampleFormat::I32 => open::<i32>(&device, config.into(), loan, error),
            SampleFormat::F64 => open::<f64>(&device, config.into(), loan, error),
            _ => None,
        };
        if let Some(stream) = stream
            && stream.play().is_ok()
        {
            self.signature = Some((id, config));
            self.stream = Some(stream);
        }
    }

    /// Like [Output::advance], with a presentation-thread notification
    /// before a stream is detached. A replacement can start reading in
    /// this same call, even if its sample rate is unchanged. Use this hook
    /// to clear live inputs that belong only to the previous device.
    pub fn advance_with(&mut self, frames: usize, before: impl FnOnce()) {
        let failed = self.failed.swap(false, Ordering::AcqRel);
        if !self.silent && (failed || Instant::now() >= self.next) {
            self.refresh(failed, before);
        }
        if self.stream.is_none() {
            self.reclaim();
            if let Some(mixer) = &mut self.local {
                discard(mixer, frames);
            }
        }
    }
}

fn replacing<T: PartialEq>(current: Option<&T>, next: Option<&T>, failed: bool, before: impl FnOnce()) -> bool {
    if current.is_some() {
        if !failed && current == next {
            return false;
        }
        before();
    }
    true
}
fn open<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    mut loan: Loan,
    failed: Arc<AtomicBool>,
) -> Option<Stream> {
    let channels = config.channels as usize;
    if channels == 0 {
        return None;
    }
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| loan.write(data, channels),
            move |e| {
                if !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied) {
                    failed.store(true, Ordering::Release);
                }
            },
            None,
        )
        .ok()
}
impl Output for Cpal {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn advance(&mut self, frames: usize) {
        self.advance_with(frames, || {});
    }
}

#[test]
fn a_live_start_spans_callback_chunks_without_allocating_or_carrying_over_a_clear() {
    let (mut control, mixer) = Mixer::new(8_000);
    let (back, _rx) = RingBuffer::new(1);
    let mut loan = Loan { mixer: Some(mixer), back };
    let (mut input, source) = crate::live(48_000, 0.2);
    control.play(Default::default(), source).unwrap();
    input.reserve(480);
    assert_eq!(input.push(&[0.5; 960]), 960);
    let mut frames = [0f32; 1024];
    crate::allocation::no_heap(|| loan.write(&mut frames, 1));
    assert!(frames[..944].iter().all(|&s| s == 0.));
    assert!(frames[1023] > 0.1);
    assert_eq!(input.take_silence(), 5664);
    assert_eq!(input.take_silence(), 0);
    assert!(input.waiting().abs_diff(480) <= 6);

    // A clear between scratch blocks cancels even a partially played
    // prefix. The new occupant has just one packet and starts at once.
    let mixer = loan.mixer.as_mut().unwrap();
    input.clear();
    input.reserve(480);
    input.push(&[0.5; 960]);
    let mut block = [[0.; 2]; 512];
    crate::allocation::no_heap(|| mixer.mix_part(&mut block, 1024));
    assert!(block.iter().all(|&s| s == [0.; 2]));
    assert_eq!(input.waiting(), 960);
    input.clear();
    input.push(&[-0.5; 960]);
    crate::allocation::no_heap(|| mixer.mix_part(&mut block, 512));
    assert!(block.iter().all(|s| s[0] <= 0.) && block[80][0] < -0.2);
    assert_eq!(input.take_silence(), 0);
    assert_eq!(input.waiting(), 0);
}

#[test]
fn a_wider_live_read_leaves_one_gap_and_then_every_size_is_covered() {
    // The first ten reads have one size, then all sizes repeat. The last
    // cases are wider than most devices, with the same size each time.
    for (rate, sizes, gaps) in [
        (48_000, &[480, 1024, 64, 160][..], 1),
        (16_000, &[160, 80, 1024, 128], 1),
        (48_000, &[480, 3000, 64], 1),
        (8_000, &[1024], 0),
        (48_000, &[4096], 0),
    ] {
        let (mut control, mut mixer) = Mixer::new(rate);
        let (mut input, source) = crate::live(48_000, 0.2);
        control.play(Default::default(), source).unwrap();
        for turn in 0..3 {
            let mut written = 0u32;
            let mut mixed = Vec::new();
            let mut clock = 0;
            for call in 0..60 {
                let call = if turn == 0 && call < 10 { 0 } else { call };
                let mut frames = vec![[0.; 2]; sizes[call % sizes.len()]];
                // The device asks again after the time that it was given. All
                // that is due by then has arrived in blocks of 10 ms.
                while written * rate <= clock * 100 {
                    input.reserve(480);
                    assert_eq!(input.push(&[0.5; 480]), 480, "{rate} Hz, {sizes:?}, turn {turn}, call {call}");
                    written += 1;
                }
                crate::allocation::no_heap(|| mixer.mix(&mut frames));
                clock += frames.len() as u32;
                mixed.extend(frames.iter().map(|s| s[0]));
            }
            let first = mixed.iter().position(|s| *s > 0.4).unwrap();
            let count = mixed[first..].windows(2).filter(|s| s[0] > 0.4 && s[1] <= 0.4).count();
            assert_eq!(count, if turn == 0 { gaps } else { 0 }, "{rate} Hz, {sizes:?}, turn {turn}");
            // Nothing that arrived in time was skipped.
            let played = written as usize * 480 - input.waiting();
            let heard = mixed.iter().filter(|s| **s > 0.).count() * 48_000 / rate as usize;
            assert!(heard.abs_diff(played) < 1000, "{rate} Hz, {sizes:?}, turn {turn}: {heard} of {played}");
            // Neither a clear nor a pause may play old samples.
            if turn == 1 {
                control.pause(0, true).unwrap();
                // One read that is wider than the queue, too.
                mixer.mix(&mut [[0.; 2]; 4096]);
                let mut frames = [[0.; 2]; 64];
                mixer.mix(&mut frames);
                assert!(frames.iter().all(|s| *s == [0.; 2]));
                control.pause(0, false).unwrap();
            }
            input.clear();
            let mut frames = [[0.; 2]; 64];
            mixer.mix(&mut frames);
            assert!(frames.iter().all(|s| *s == [0.; 2]));
        }
    }
}

#[test]
fn a_same_rate_fallback_clears_live_audio_before_its_first_read() {
    let (mut controller, mut mixer) = Mixer::new(48_000);
    let (mut input, source) = crate::live(48_000, 0.1);
    let _playing = controller.play(Default::default(), source).unwrap();
    input.push(&[0.5; 2400]);
    mixer.mix(&mut [[0.; 2]; 960]);
    let first = ("headphones", 48_000);
    let other = ("speaker", 48_000);
    assert!(!replacing(Some(&first), Some(&first), false, || input.clear()));
    assert!(input.waiting() > 0);
    assert!(replacing(Some(&first), Some(&other), false, || input.clear()));
    assert_eq!(input.waiting(), 0);
    let mut block = [[0.; 2]; 4096];
    mixer.mix(&mut block);
    assert!(block.iter().all(|&frame| frame == [0.; 2]));
    input.push(&[0.5; 960]);
    assert!(replacing(Some(&other), Some(&other), true, || input.clear()));
    assert_eq!(input.waiting(), 0);
}

#[test]
fn callback_returns_transport() {
    let (mut control, mixer) = Mixer::new(48000);
    let (back, mut rx) = RingBuffer::new(1);
    let mut loan = Loan { mixer: Some(mixer), back };
    let handle =
        control.play(Default::default(), crate::Clip::generated(48000, vec![[0.5; 2]; 4096]).unwrap()).unwrap();
    let mut out = [0i16; 4096];
    crate::allocation::no_heap(|| loan.write(&mut out, 4));
    assert!(control.load().is_finite() && control.load() > 0.);
    assert!(out[4092] > 16000);
    assert_eq!(out[4095], 0);
    crate::allocation::no_heap(|| drop(loan));
    let mut fallback = Cpal::new(rx.pop().unwrap());
    assert!(!fallback.connected());
    fallback.advance(512);
    assert_eq!(handle.position(), Some(1536. / 48000.));
}

/// Milliseconds from the first block of a new talkspurt to its first audible sample,
/// with a device that asks for 480 frames each 10 ms.
#[cfg(test)]
fn start_ms(mixer: &mut Mixer, input: &mut crate::LiveIn) -> f32 {
    input.clear();
    let mut heard = Vec::new();
    for _ in 0..40 {
        input.reserve(480);
        assert_eq!(input.push(&[0.5; 480]), 480);
        let mut frames = [[0.; 2]; 480];
        mixer.mix(&mut frames);
        heard.extend(frames.map(|s| s[0]));
    }
    heard.iter().position(|s| *s > 0.1).expect("speech never started") as f32 / 48.
}

#[test]
fn one_wide_read_does_not_delay_speech_for_the_rest_of_the_game() {
    let (mut control, mut mixer) = Mixer::new(48_000);
    let (mut input, source) = crate::live(48_000, 0.2);
    let _playing = control.play(Default::default(), source).unwrap();
    // The control: a device that never read more than 10 ms.
    mixer.mix(&mut [[0.; 2]; 480]);
    let before = start_ms(&mut mixer, &mut input);
    assert!(before < 40., "{before} ms without a wide read");
    // One wide read while nobody speaks, then a quiet minute of ordinary ones.
    input.clear();
    mixer.mix(&mut [[0.; 2]; 6144]);
    for _ in 0..6000 {
        mixer.mix(&mut [[0.; 2]; 480]);
    }
    let after = start_ms(&mut mixer, &mut input);
    assert!(after < 40., "speech starts after {after} ms, and after {before} ms before the wide read");

    // The last speech ended without a mark, so the sound ran dry.
    for _ in 0..10 {
        mixer.mix(&mut [[0.; 2]; 480]);
    }
    assert!(start_ms(&mut mixer, &mut input) > before);
    input.clear();
    for _ in 0..600 {
        mixer.mix(&mut [[0.; 2]; 480]);
    }
    assert_eq!(start_ms(&mut mixer, &mut input), before);
}

#[test]
fn another_device_at_the_same_rate_does_not_inherit_the_wide_reads_of_the_old_one() {
    let (mut control, mixer) = Mixer::new(48_000);
    let (back, mut rx) = RingBuffer::new(1);
    let mut old = Loan { mixer: Some(mixer), back };
    old.write(&mut [0f32; 6144], 1);
    drop(old);
    // What `refresh` does with the mixer that comes back.
    let mut mixer = rx.pop().unwrap();
    mixer.rate = 48_000;
    // The game gives the new device a new stream.
    let (mut input, source) = crate::live(48_000, 0.2);
    let _playing = control.play(Default::default(), source).unwrap();
    for _ in 0..100 {
        mixer.mix(&mut [[0.; 2]; 480]);
    }
    let after = start_ms(&mut mixer, &mut input);
    assert!(after < 40., "speech starts after {after} ms");
}
