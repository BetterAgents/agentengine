use crate::{FRAME, RATE, mic::Resample};
use agentengine_audio::Tap;
use agentengine_core::{Fault, Result};
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{
        AdaptiveDigital, EchoCanceller, EchoCanceller3Config, GainController2, NoiseSuppression, NoiseSuppressionLevel,
    },
};
use sonora_agc2::vad_wrapper::VoiceActivityDetectorWrapper;

pub(crate) const BLOCK: usize = FRAME / 2;
pub(crate) type Block = [f32; BLOCK];

// The render clock is independent of the input clock. Only the echo canceller
// gets this signal. A missing reference is silence, never more microphone.
pub(crate) struct Reference {
    tap: Tap,
    convert: Resample,
    scratch: Vec<f32>,
    filled: usize,
}

impl Reference {
    pub fn new(tap: Tap) -> Result<Self> {
        let convert = Resample::new(tap.rate())?;
        Ok(Self { tap, convert, scratch: Vec::new(), filled: 0 })
    }

    pub fn read(&mut self, recent: bool) -> Result<Block> {
        self.read_with(recent, Tap::read)
    }

    // A new capture interval cannot finish a block begun before the gap.
    pub fn discard_partial(&mut self) {
        self.filled = 0;
        self.convert.reset();
    }

    fn read_with(&mut self, recent: bool, mut pull: impl FnMut(&mut Tap, &mut [f32]) -> usize) -> Result<Block> {
        let rate = self.tap.rate();
        if self.convert.rate != rate {
            self.convert = Resample::new(rate)?;
            self.filled = 0;
        }
        let mut out = [0.; BLOCK];
        // Before arming and after a stall, take the newest complete block.
        // A full 16384-frame tap holds 205 blocks at 8 kHz. Bound the
        // drain even if the mixer is producing faster than real time.
        let limit = if recent { 256 } else { 1 };
        for _ in 0..limit {
            self.scratch.resize(self.convert.needed(BLOCK), 0.);
            // The output callback may split a 10 ms block anywhere.
            self.filled += pull(&mut self.tap, &mut self.scratch[self.filled..]);
            if self.filled < self.scratch.len() {
                break;
            }
            self.filled = 0;
            let mut src = self.scratch.iter().copied();
            self.convert.read(&mut out, || src.next());
        }
        Ok(out)
    }
}

#[test]
fn talk_a_render_discontinuity_forgets_partial_samples_and_filter_history() {
    for rate in [11025, 48000, 96000] {
        let (mut control, _mixer) = agentengine_audio::Mixer::new(rate);
        let mut tap = Reference::new(control.tap()).unwrap();
        tap.read_with(false, |_, dst| {
            dst.fill(0.75);
            dst.len()
        })
        .unwrap();
        tap.read_with(false, |_, dst| {
            dst.fill(0.5);
            dst.len() / 2
        })
        .unwrap();
        assert!(tap.filled > 0);
        tap.discard_partial();
        let after = tap
            .read_with(false, |_, dst| {
                assert_eq!(dst.len(), (rate as usize).div_ceil(100));
                dst.fill(0.);
                dst.len()
            })
            .unwrap();
        assert_eq!(after, [0.; BLOCK]);
    }
}

#[test]
fn talk_catches_up_the_render_reference_and_keeps_the_partial_block() {
    let (mut control, _mixer) = agentengine_audio::Mixer::new(RATE);
    let mut tap = Reference::new(control.tap()).unwrap();
    let mut backlog = vec![0.125; 33 * BLOCK];
    backlog.extend([0.25; BLOCK]);
    backlog.extend([0.5; BLOCK / 2]);
    let mut queued = &backlog[..];
    let out = tap
        .read_with(true, |_, dst| {
            let n = dst.len().min(queued.len());
            dst[..n].copy_from_slice(&queued[..n]);
            queued = &queued[n..];
            n
        })
        .unwrap();
    assert_eq!(out, [0.25; BLOCK]);
    assert!(queued.is_empty());
    let next = tap
        .read_with(false, |_, dst| {
            dst.fill(0.75);
            dst.len()
        })
        .unwrap();
    assert_eq!(next[..BLOCK / 2], [0.5; BLOCK / 2]);
    assert_eq!(next[BLOCK / 2..], [0.75; BLOCK / 2]);
}

pub(crate) fn level(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

// A digital loopback can arrive in exactly the same block as the render
// signal, before the acoustic filter expects an echo. Subtract the common
// part only when it accounts for at least 99% of the microphone power.
fn remove_loopback(mic: &mut Block, render: &Block) {
    let dot = |a: &Block, b: &Block| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
    let power = dot(render, render);
    let common = dot(mic, render);
    if common * common > 0.99 * power * dot(mic, mic) {
        let gain = common / power;
        for (sample, reference) in mic.iter_mut().zip(render) {
            *sample = (*sample - reference * gain).clamp(-1., 1.);
        }
    }
}

pub(crate) struct Clean {
    pub echo: bool,
    audio: AudioProcessing,
    detector: VoiceActivityDetectorWrapper,
    noise: u8,
    render: u8,
    voice: u8,
    input: f32,
    near: u8,
    gain: f32,
}

impl Clean {
    pub fn new(echo: bool) -> Self {
        let config = Config {
            echo_canceller: echo.then(EchoCanceller::default),
            noise_suppression: echo
                .then(|| NoiseSuppression { level: NoiseSuppressionLevel::Low, ..Default::default() }),
            gain_controller2: Some(GainController2 {
                adaptive_digital: Some(AdaptiveDigital { initial_gain_db: 0., max_gain_db: 12., ..Default::default() }),
                ..Default::default()
            }),
            ..Default::default()
        };

        // Cover 180 ms of render history (4 ms blocks) before the delay
        // estimate settles. A smaller initial echo gain preserves more of
        // the first near syllables while the filter learns the room.
        let mut aec = EchoCanceller3Config::default();
        aec.echo_model.render_post_window_size = 45;
        aec.ep_strength.default_gain = 0.3;
        // Once the near voice dominates, let its quieter consonants
        // through even under a loud far voice.
        let near = &mut aec.suppressor.dominant_nearend_detection;
        near.trigger_threshold = 5;
        near.hold_duration = 80;
        aec.ep_strength.nearend_len = 0.5;
        let tuning = &mut aec.suppressor.nearend_tuning;
        for band in [&mut tuning.mask_lf, &mut tuning.mask_hf] {
            band.enr_transparent = 3.;
            band.enr_suppress = 30.;
        }
        let mono = StreamConfig::new(RATE, 1);
        let audio = AudioProcessing::builder()
            .config(config)
            .capture_config(mono)
            .render_config(mono)
            .echo_canceller3_config(aec)
            .build();
        let detector = VoiceActivityDetectorWrapper::new(sonora_simd::detect_backend(), RATE as i32);
        Self { echo, audio, detector, noise: 0, render: 0, voice: 0, input: 0., near: 0, gain: 1. }
    }

    pub fn process(&mut self, mut mic: Block, reference: Option<&Block>, out: &mut Block) -> Result<bool> {
        let failure = |error| {
            Fault::new(format!("voice processing failed: {error}"))
                .fix("check the microphone and output formats and restart voice")
        };
        if let Some(reference) = reference {
            self.audio.process_render_f32(&[reference], &mut [out]).map_err(failure)?;
            self.render = if level(reference) > 0.001 {
                remove_loopback(&mut mic, reference);
                25
            } else {
                self.render.saturating_sub(1)
            };
        }
        self.audio.process_capture_f32(&[&mic], &mut [out]).map_err(failure)?;
        // The standalone detector takes the same floating point PCM16 range
        // as Sonora's internal gain controller.
        let scaled = out.map(|v| v * 32768.);
        let probability = self.detector.analyze(&scaled);
        let rms = level(out);

        // Two consecutive decisions reject clicks. A loud echo can still
        // sound like speech after cancellation. Compare it to recent input
        // levels (the canceller adds delay) while the speakers are active.
        // Raise the floor from -55 to -45 dBFS for 250 ms after playback.
        self.input = level(&mic).max(self.input * 0.9);
        let relative = 0.316 * self.input;
        let threshold = if self.render > 0 { 0.00562_f32.max(relative) } else { 0.00178 };
        self.voice = if probability > 0.7 && rms > threshold { self.voice.saturating_add(1) } else { 0 };
        self.near = if self.voice >= 2 { 70 } else { self.near.saturating_sub(1) };

        // During adaptation a faint copy of a loud speaker can remain.
        // Expand only this quiet residual, leaving a 700 ms margin around
        // near speech. Pass speech within 10 dB of its original level and
        // anything above -26 dBFS.
        let floor = relative.min(0.05);
        let gain = if self.render > 0 && self.near == 0 && rms < floor { (rms / floor).powi(3).max(0.05) } else { 1. };
        if self.gain != 1. || gain != 1. {
            // Ramp across one millisecond to avoid a click at a block boundary.
            let (ramp, rest) = out.split_at_mut(RATE as usize / 1000);
            let delta = (gain - self.gain) / ramp.len() as f32;
            for (i, sample) in ramp.iter_mut().enumerate() {
                *sample *= self.gain + delta * i as f32;
            }
            for sample in rest {
                *sample *= gain;
            }
            self.gain = gain;
        }

        // Start gently so a voice present at the first press doesn't become
        // part of the noise estimate. Switch once, after 300 ms of background
        // sound. During double talk allow an extra 700 ms for pauses in speech.
        if self.noise < 30 {
            self.noise =
                if (self.near == 0 || reference.is_none()) && probability < 0.4 && (rms >= 0.001 || self.render > 0) {
                    self.noise + 1
                } else {
                    0
                };
            if self.noise == 30 {
                let mut config = self.audio.config().clone();
                config.noise_suppression = Some(NoiseSuppression::default());
                self.audio.apply_config(config);
            }
        }

        Ok(self.voice >= 2)
    }
}

#[test]
fn talk_removing_a_digital_copy_preserves_quiet_independent_sound() {
    let reference = std::array::from_fn(|i| if i % 2 == 0 { 0.5 } else { -0.5 });
    let near: Block = std::array::from_fn(|i| if i % 4 < 2 { 0.01 } else { -0.01 });
    for gain in [-0.5, 0.7] {
        let mut mic = std::array::from_fn(|i| near[i] + gain * reference[i]);
        remove_loopback(&mut mic, &reference);
        assert!(mic.iter().zip(near).all(|(a, b)| (a - b).abs() < 0.00001));
    }
    let mut mic = near;
    remove_loopback(&mut mic, &reference);
    assert_eq!(mic, near);
}
