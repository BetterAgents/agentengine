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

    pub fn read(&mut self) -> Result<Block> {
        let rate = self.tap.rate();
        if self.convert.rate != rate {
            self.convert = Resample::new(rate)?;
            self.filled = 0;
        }
        self.scratch.resize(self.convert.needed(BLOCK), 0.);
        // The output callback may split a 10 ms block anywhere. Preserve a
        // partial block until the rest arrives, just as on the capture side.
        self.filled += self.tap.read(&mut self.scratch[self.filled..]);
        if self.filled < self.scratch.len() {
            return Ok([0.; BLOCK]);
        }
        self.filled = 0;
        let mut src = self.scratch.iter().copied();
        let mut out = [0.; BLOCK];
        self.convert.read(&mut out, || src.next());
        Ok(out)
    }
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
    audio: AudioProcessing,
    detector: VoiceActivityDetectorWrapper,
    noise: i8,
    render: u8,
    voice: u8,
    input: f32,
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
        Self { audio, detector, noise: 0, render: 0, voice: 0, input: 0. }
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
        let threshold = if self.render > 0 { 0.00562_f32.max(0.316 * self.input) } else { 0.00178 };
        self.voice = if probability > 0.7 && rms > threshold { self.voice.saturating_add(1) } else { 0 };

        // Start gently so a voice present at the first press doesn't become
        // part of the noise estimate. Switch once, after 300 ms of background
        // sound. During double talk allow an extra 700 ms for pauses in speech.
        if self.noise < 30 {
            self.noise = if self.voice >= 2 && reference.is_some() {
                -70
            } else if self.noise < 0 || (probability < 0.4 && (rms >= 0.001 || self.render > 0)) {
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
