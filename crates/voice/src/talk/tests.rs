use super::*;
use crate::{File, Tone, mic::tests::wav};
use opus_pure::OpusDecoder;
use std::{
    f32::consts::TAU,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(super) struct Wire {
    pub packets: Mutex<Vec<Packet>>,
    pub loss: f32,
    pub full: bool,
}

impl Line for Wire {
    fn send(&self, packet: &Packet) -> bool {
        self.packets.lock().unwrap().push(packet.clone());
        !self.full
    }
    fn next(&self) -> Option<Packet> {
        None
    }
    fn loss(&self) -> f32 {
        self.loss
    }
}

#[derive(Default)]
struct Counts {
    reads: usize,
    closes: usize,
}

struct Counting {
    counts: Arc<Mutex<Counts>>,
    sample: f32,
    fail: Option<usize>,
}

impl Mic for Counting {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        let mut counts = self.counts.lock().unwrap();
        counts.reads += 1;
        if self.fail == Some(counts.reads) {
            return Err(Fault::new("lost input").fix("reconnect the input"));
        }
        mono.fill(self.sample);
        Ok(mono.len())
    }
    fn close(&mut self) {
        self.counts.lock().unwrap().closes += 1;
    }
    fn device(&self) -> &str {
        "test input"
    }
}

fn counted(open: bool, sample: f32, fail: Option<usize>) -> (Talker, Arc<Mutex<Counts>>) {
    let counts = Arc::new(Mutex::new(Counts::default()));
    let mic = Counting { counts: counts.clone(), sample, fail };
    (Talker::new(Box::new(mic), None, How { open, ..How::default() }).unwrap(), counts)
}

#[test]
fn push_to_talk_reads_only_during_the_press_and_its_tail() {
    for before in [10, 11] {
        for held in [3, 4] {
            let wire = Wire::default();
            let (mut talk, counts) = counted(false, 0.25, None);
            assert_eq!(talk.state().device, "test input");
            for _ in 0..before {
                talk.step(false, &wire).unwrap();
            }
            assert_eq!(counts.lock().unwrap().reads, 0);
            for _ in 0..held {
                talk.step(true, &wire).unwrap();
            }
            assert_eq!(talk.state().level, 0.25);
            for _ in 0..19 {
                talk.step(false, &wire).unwrap();
            }
            assert_eq!(counts.lock().unwrap().closes, 0);
            talk.step(false, &wire).unwrap();
            assert_eq!(counts.lock().unwrap().reads, held + 20);
            assert_eq!(counts.lock().unwrap().closes, 1);
            assert_eq!(talk.state().level, 0.);
            assert!(!talk.state().speech);
            assert!(talk.frame.iter().all(|s| *s == 0.) && talk.encoder.is_none());
            let sent = wire.packets.lock().unwrap().len();
            for _ in 0..60 {
                talk.step(false, &wire).unwrap();
            }
            assert_eq!(counts.lock().unwrap().reads, held + 20);
            let packets = wire.packets.lock().unwrap();
            assert_eq!(packets.len(), sent);
            assert_eq!(packets[0].number, before as u16 / 2);
            assert_eq!(packets.last().unwrap().number, ((before + held + 20 - 1) / 2) as u16);
            assert_eq!(packets.iter().filter(|p| p.last).count(), 1);
            assert!(packets.last().unwrap().last);
            assert!(packets.iter().all(|p| !p.data.is_empty()));
            drop(packets);
            talk.step(true, &wire).unwrap();
            drop(talk);
            assert_eq!(counts.lock().unwrap().closes, 2);
        }
    }
}

#[test]
fn a_failed_half_packet_is_discarded_and_the_microphone_returns() {
    let wire = Wire::default();
    let (mut talk, counts) = counted(false, 0.1, Some(2));
    talk.step(true, &wire).unwrap();
    let error = talk.step(true, &wire).unwrap_err();
    assert_eq!(error.cause, "lost input");
    assert_eq!(talk.state().level, 0.);
    assert_eq!(counts.lock().unwrap().closes, 1);
    for _ in 0..100 {
        talk.step(true, &wire).unwrap();
    }
    assert_eq!(counts.lock().unwrap().reads, 2);
    assert!(wire.packets.lock().unwrap().is_empty());
    talk.step(true, &wire).unwrap();
    talk.step(true, &wire).unwrap();
    let packets = wire.packets.lock().unwrap();
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].number, 51);
}

#[test]
fn silence_never_transmits_and_the_meter_distinguishes_zeros_from_no_device() {
    for open in [false, true] {
        let (mut talk, counts) = counted(open, 0., None);
        let wire = Wire::default();
        for _ in 0..101 {
            talk.step(false, &wire).unwrap();
        }
        assert_eq!(counts.lock().unwrap().reads, 0);
        assert!(!talk.state().zeros);
        for i in 0..99 {
            talk.step(i == 0 || !open, &wire).unwrap();
        }
        assert!(!talk.state().zeros);
        talk.step(!open, &wire).unwrap();
        assert!(talk.state().zeros);
        assert!(!talk.state().speech && !talk.state().clipping);
        assert!(wire.packets.lock().unwrap().is_empty());
        assert!(talk.encoder.is_none());
    }
}

#[test]
fn the_held_key_can_send_a_signal_below_the_voice_detector_threshold() {
    for open in [false, true] {
        let mic = Tone::new(440., 0.0015).unwrap();
        let mut talk = Talker::new(Box::new(mic), None, How { open, ..How::default() }).unwrap();
        let wire = Wire::default();
        for _ in 0..10 {
            talk.step(true, &wire).unwrap();
            assert!(!talk.state().speech);
        }
        assert_eq!(wire.packets.lock().unwrap().len(), if open { 0 } else { 5 });
    }
}

#[test]
fn clips_are_metered_and_invalid_samples_fault_without_sending() {
    for sample in [1., -1., 2., -f32::MAX] {
        let (mut talk, _) = counted(false, sample, None);
        let wire = Wire::default();
        talk.step(true, &wire).unwrap();
        assert!(talk.state().clipping);
        assert_eq!(talk.state().level, 1.);
    }
    for sample in [f32::NAN, f32::INFINITY] {
        let (mut talk, _) = counted(false, sample, None);
        let wire = Wire::default();
        let fault = talk.step(true, &wire).unwrap_err();
        assert!(fault.cause.contains("test input") && !fault.fix.is_empty());
        assert!(wire.packets.lock().unwrap().is_empty());
    }
    struct TooMany;
    impl Mic for TooMany {
        fn read(&mut self, _: &mut [f32]) -> Result<usize> {
            Ok(usize::MAX)
        }
    }
    let mut talk = Talker::new(Box::new(TooMany), None, How::default()).unwrap();
    assert!(talk.step(true, &Wire::default()).is_err());
}

// A pulse train with a moving fundamental and two changing formants.
pub(super) fn syllables(seconds: usize) -> Vec<f32> {
    let mut phase = 0.;
    (0..seconds * RATE as usize)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let movement = (TAU * t * 1.6).sin();
            let pitch = 153. + 28. * movement;
            phase = (phase + TAU * pitch / RATE as f32) % TAU;
            let mut y = 0.;
            for k in 1..19 {
                let f = pitch * k as f32;
                let peak = |center: f32, width: f32| 1. / (1. + ((f - center) / width).powi(2));
                let formants = peak(570. + 190. * movement, 120.) + 0.5 * peak(1730. - 290. * movement, 160.);
                y += (k as f32 * phase).sin() * formants;
            }
            y * (0.12 + 0.05 * (TAU * t * 4.).sin())
        })
        .collect()
}

pub(super) fn file(samples: &[f32]) -> File {
    let bytes = samples.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    File::wav(&wav(RATE, 1, 3, 32, &bytes)).unwrap()
}

#[test]
fn open_microphone_hears_a_quiet_voice_after_arming_then_ends() {
    let samples =
        syllables(1).into_iter().map(|s| s * 0.06).chain(std::iter::repeat_n(0., RATE as usize)).collect::<Vec<_>>();
    let wire = Wire::default();
    let mut talk = Talker::new(Box::new(file(&samples)), None, How { open: true, ..How::default() }).unwrap();
    for _ in 0..120 {
        talk.step(false, &wire).unwrap();
    }
    assert!(wire.packets.lock().unwrap().is_empty());
    let mut spoken = 0;
    for i in 0..200 {
        talk.step(i == 0, &wire).unwrap();
        spoken += usize::from(talk.state().speech);
    }
    let packets = wire.packets.lock().unwrap();
    assert!(spoken > 20, "speech in {spoken} blocks");
    assert!(packets.len() > 20 && packets.len() < 65, "{} packets", packets.len());
    assert!(packets[0].number >= 60 && packets.last().unwrap().last);
}

#[test]
fn far_only_does_not_open_the_microphone() {
    let far = syllables(4);
    for (ms, gain) in [(0, 0.5), (5, 0.5), (60, 0.25), (60, 0.5), (60, 0.85), (180, 0.5)] {
        let mut input = vec![0.; far.len()];
        for (sample, render) in input[ms * 48..].iter_mut().zip(&far) {
            *sample = render * gain;
        }
        let wire = Wire::default();
        let mut talk = Talker::new(Box::new(file(&input)), None, How { open: true, ..How::default() }).unwrap();
        for (i, chunk) in far.chunks_exact(BLOCK).enumerate() {
            talk.advance(i == 0, &wire, Ok(Some(chunk.try_into().unwrap()))).unwrap();
        }
        assert_eq!(wire.packets.lock().unwrap().len(), 0, "{ms} ms, gain {gain}");
    }
}

#[test]
fn silence_and_dropped_packets_count_across_wrap_and_loss_is_bounded() {
    let mut talk = Talker::new(Box::new(Tone::new(300., 0.25).unwrap()), None, How::default()).unwrap();
    let mut wire = Wire { full: true, ..Wire::default() };
    for _ in 0..2 * (u16::MAX as usize - 1) {
        talk.step(false, &wire).unwrap();
    }
    for (loss, expected) in [(0.1, 10), (f32::NAN, 0), (5., 100), (-3., 0)] {
        wire.loss = loss;
        talk.step(true, &wire).unwrap();
        talk.step(true, &wire).unwrap();
        let enc = talk.encoder.as_ref().unwrap();
        assert!(enc.use_inband_fec && enc.bitrate_bps == 24000 && enc.complexity == 5);
        assert_eq!(enc.packet_loss_perc, expected);
    }
    let numbers = wire.packets.lock().unwrap().iter().map(|p| p.number).collect::<Vec<_>>();
    assert_eq!(numbers, [65534, 65535, 0, 1]);
}

pub(super) fn encode(samples: &[f32]) -> Vec<Packet> {
    let mut talk = Talker::new(Box::new(file(samples)), None, How::default()).unwrap();
    let wire = Wire { loss: 0.10, ..Wire::default() };
    for _ in samples.chunks_exact(BLOCK) {
        talk.step(true, &wire).unwrap();
    }
    wire.packets.into_inner().unwrap()
}

#[test]
fn wav_sends_repeatable_twenty_ms_frames_with_repair_data() {
    let samples = syllables(1);
    let packets = encode(&samples);
    assert_eq!(packets, encode(&samples));
    assert_eq!(packets.len(), 50);
    let mut decoded = OpusDecoder::new(RATE as i32, 1).unwrap();
    let mut repaired = OpusDecoder::new(RATE as i32, 1).unwrap();
    let mut concealed = OpusDecoder::new(RATE as i32, 1).unwrap();
    let mut recovered = 0;
    for (i, p) in packets.iter().enumerate() {
        assert_eq!(p.number, i as u16);
        assert!(p.speaker == 0 && p.level <= 15 && (1..=250).contains(&p.data.len()));
        assert_eq!(opus_pure::packet::samples_48k(&p.data).unwrap(), FRAME);
        assert_eq!(opus_pure::packet::channels(&p.data).unwrap(), 1);
        let mut clean = [0.; FRAME];
        let mut a = [0.; FRAME];
        let mut b = [0.; FRAME];
        assert_eq!(decoded.decode(&p.data, FRAME, &mut clean).unwrap(), FRAME);
        if i % 8 == 3 {
            assert_eq!(repaired.decode_fec(&packets[i + 1].data, FRAME, &mut a).unwrap(), FRAME);
            assert_eq!(concealed.decode(&[], FRAME, &mut b).unwrap(), FRAME);
            if a != b && level(&a) > 0.01 {
                recovered += 1;
            }
            // Prime both decoders identically before the next comparison.
            repaired.reset_state().unwrap();
            concealed.reset_state().unwrap();
        } else {
            repaired.decode(&p.data, FRAME, &mut a).unwrap();
            concealed.decode(&p.data, FRAME, &mut b).unwrap();
        }
        assert!(clean.iter().all(|v| v.is_finite()) && level(&clean) > 0.01);
    }
    assert!(recovered >= 4, "recovered {recovered} packets");
}

#[test]
fn release_before_the_first_sample_cancels_a_pending_input() {
    struct Pending(Arc<Mutex<Counts>>);
    impl Mic for Pending {
        fn read(&mut self, _: &mut [f32]) -> Result<usize> {
            self.0.lock().unwrap().reads += 1;
            Ok(0)
        }
        fn close(&mut self) {
            self.0.lock().unwrap().closes += 1;
        }
    }
    let counts = Arc::new(Mutex::new(Counts::default()));
    let mut talk = Talker::new(Box::new(Pending(counts.clone())), None, How::default()).unwrap();
    let wire = Wire::default();
    for _ in 0..110 {
        talk.step(true, &wire).unwrap();
    }
    assert!(!talk.state().zeros);
    for _ in 0..20 {
        talk.step(false, &wire).unwrap();
    }
    let counts = counts.lock().unwrap();
    assert_eq!((counts.reads, counts.closes), (110, 1));
    assert!(wire.packets.lock().unwrap().is_empty());
}

#[test]
fn reopening_does_not_replay_old_codec_or_microphone_samples() {
    let (mut talk, _) = counted(false, 0.25, None);
    let wire = Wire::default();
    for _ in 0..2 {
        for _ in 0..4 {
            talk.step(true, &wire).unwrap();
        }
        for _ in 0..28 {
            talk.step(false, &wire).unwrap();
        }
    }
    let sent = wire.packets.lock().unwrap();
    assert_eq!(sent.len(), 24);
    assert_eq!(sent[0].data, sent[12].data);
    assert!(sent[11].last && sent[23].last);
    assert_eq!(sent[12].number, 16);
}

#[test]
fn pressing_again_in_the_other_half_of_an_ending_packet_keeps_unique_numbers() {
    let (mut talk, counts) = counted(false, 0.25, None);
    let wire = Wire::default();
    talk.step(true, &wire).unwrap();
    for _ in 0..20 {
        talk.step(false, &wire).unwrap();
    }
    for _ in 0..3 {
        talk.step(true, &wire).unwrap();
    }
    let sent = wire.packets.lock().unwrap();
    assert!(sent[10].last);
    assert_eq!(sent[11].number, 11);
    assert!(sent.windows(2).all(|pair| pair[1].number == pair[0].number + 1));
    assert_eq!(counts.lock().unwrap().reads, 24);
}

#[test]
fn a_silent_release_leaves_the_second_half_available_for_a_new_press() {
    let mut signal = vec![0.; 21 * BLOCK];
    signal.extend([0.25; BLOCK]);
    let mut talk = Talker::new(Box::new(file(&signal)), None, How::default()).unwrap();
    let wire = Wire::default();
    talk.step(true, &wire).unwrap();
    for _ in 0..20 {
        talk.step(false, &wire).unwrap();
    }
    assert!(wire.packets.lock().unwrap().is_empty());
    talk.step(true, &wire).unwrap();
    let packets = wire.packets.lock().unwrap();
    assert_eq!(packets.len(), 1);
    assert_eq!(packets[0].number, 10);
}

#[test]
fn a_reference_error_also_closes_a_live_microphone() {
    let (mut talk, counts) = counted(false, 0.25, None);
    let wire = Wire::default();
    talk.step(true, &wire).unwrap();
    let bad_rate = Fault::new("invalid output rate").fix("choose another output");
    assert!(talk.advance(false, &wire, Err(bad_rate)).is_err());
    let counts = counts.lock().unwrap();
    assert_eq!((counts.reads, counts.closes), (1, 1));
    assert!(wire.packets.lock().unwrap().is_empty());
}

#[test]
fn a_silent_tap_keeps_the_microphone_separate() {
    let (mut control, _mixer) = agentengine_audio::Mixer::new(44100);
    let mic = Tone::new(500., 0.).unwrap();
    let mut talk = Talker::new(Box::new(mic), Some(control.tap()), How { open: true, ..How::default() }).unwrap();
    let wire = Wire::default();
    for i in 0..125 {
        talk.step(i == 0, &wire).unwrap();
    }
    assert!(wire.packets.lock().unwrap().is_empty());
    assert!(talk.state().zeros);
    assert!(!talk.state().talking);
}

#[test]
fn background_noise_is_reduced_without_opening_the_gate() {
    let mut seed = 19u32;
    let mut hiss = 0.;
    let mut input = Vec::new();
    let mut output = Vec::new();
    let mut clean = Clean::new(false);
    let mut trigger = 0;
    for _ in 0..200 {
        let block = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            hiss += 0.12 * (seed as f32 / u32::MAX as f32 - 0.5 - hiss);
            hiss * 0.15
        });
        let mut out = [0.; BLOCK];
        trigger += usize::from(clean.process(block, None, &mut out).unwrap());
        input.extend(block);
        output.extend(out);
    }
    let after = RATE as usize;
    assert_eq!(trigger, 0);
    let ratio = level(&output[after..]) / level(&input[after..]);
    assert!(ratio < 0.6, "remaining RMS {ratio}");
}

struct Sink;
impl crate::Ear for Sink {
    fn push(&mut self, _: u8, _: &[f32]) {}
    fn waiting(&self, _: u8) -> usize {
        0
    }
}

#[test]
fn talk_worker_drops_pre_gap_speech_and_only_reopens_on_a_new_press() {
    use crate::{CaptureWorker, mic::tests::simulated};
    for (missed, pending) in [(2, 3), (0, 16)] {
        let (mut control, _mixer) = agentengine_audio::Mixer::new(RATE);
        let voice = crate::tests::manual(Box::new(Sink));
        let (mic, starts) = simulated();
        voice.input(Some(mic), Some(control.tap()), How::default());
        let wire = Wire::default();
        let ports = Ports { controls: &voice.controls, line: &wire };
        let mut worker = CaptureWorker::default();
        worker.step(&ports, 9);
        assert!(starts.try_recv().is_err());

        voice.talk(true);
        worker.step(&ports, 0);
        let mut record = starts.try_recv().unwrap();
        // Fill the echo canceller, encoder and first half of the next packet.
        for block in syllables(1).chunks_exact(BLOCK).take(6) {
            record(block);
            worker.step(&ports, 0);
        }
        let talk = worker.talker.as_ref().unwrap();
        assert!(talk.encoder.is_some());
        assert!(level(&talk.frame[..BLOCK]) > 0.01);
        let sent = wire.packets.lock().unwrap().len();
        assert!(sent > 0);

        record(&vec![0.75; pending * BLOCK]);
        worker.step(&ports, missed);
        let talk = worker.talker.as_ref().unwrap();
        assert_eq!(talk.state.level, 0.);
        assert_eq!(talk.frame, [0.; FRAME]);
        assert!(talk.encoder.is_none());
        for _ in 0..4 {
            record(&[0.; BLOCK]);
            worker.step(&ports, 0);
            assert_eq!(worker.talker.as_ref().unwrap().state.level, 0.);
        }
        assert_eq!(wire.packets.lock().unwrap().len(), sent);
        assert!(starts.try_recv().is_err());
        record(&[-0.125; BLOCK]);
        worker.step(&ports, 0);
        assert_eq!(worker.talker.as_ref().unwrap().state.level, 0.125);

        // Expire the tail during a stall. A late callback on the old
        // stream cannot reach the newly authorized microphone.
        record(&[0.75; 3 * BLOCK]);
        voice.controls.lock().unwrap().talk(false, Instant::now() - crate::TAIL);
        worker.step(&ports, 24);
        record(&[0.75; BLOCK]);
        worker.step(&ports, 0);
        assert!(starts.try_recv().is_err());
        voice.talk(true);
        worker.step(&ports, 0);
        let mut fresh = starts.try_recv().unwrap();
        record(&[0.75; BLOCK]);
        for _ in 0..4 {
            fresh(&[0.; BLOCK]);
            worker.step(&ports, 0);
        }
        assert_eq!(wire.packets.lock().unwrap().len(), sent);
        fresh(&[0.0625; BLOCK]);
        worker.step(&ports, 0);
        assert_eq!(worker.talker.as_ref().unwrap().state.level, 0.0625);
    }
}

#[test]
fn talk_worker_realigns_the_mixer_after_stalls_overruns_and_mute() {
    use agentengine_audio::{Clip, Mixer, Player};
    for (missed, pending, mute) in [(2, 3, false), (0, 16, false), (24, 3, true)] {
        let (mut control, mut mixer) = Mixer::new(RATE);
        let mut frames = vec![[0.25; 2]; 4 * BLOCK];
        frames.extend([[-0.5; 2]; 4 * BLOCK]);
        let tap = control.tap();
        control.play(Player::default(), Clip::generated(RATE, frames).unwrap()).unwrap();
        let voice = crate::tests::manual(Box::new(Sink));
        let (mic, starts) = crate::mic::tests::simulated();
        voice.input(Some(mic), Some(tap), How::default());
        let wire = Wire::default();
        let ports = Ports { controls: &voice.controls, line: &wire };
        let mut worker = crate::CaptureWorker::default();
        voice.talk(true);
        worker.step(&ports, 0);
        let mut record = starts.try_recv().unwrap();
        let mut block = [[0.; 2]; BLOCK];
        mixer.mix(&mut block[..BLOCK / 2]);
        record(&[0.; BLOCK]);
        worker.step(&ports, 0);
        // Leave a fraction of a render block on both sides of the gap.
        mixer.mix(&mut [[0.; 2]; 3 * BLOCK + BLOCK / 4]);
        record(&vec![0.75; pending * BLOCK]);
        if mute {
            voice.controls.lock().unwrap().talk(false, Instant::now() - crate::TAIL);
        }
        worker.step(&ports, missed);
        if mute {
            mixer.mix(&mut block[..BLOCK / 2]);
            worker.step(&ports, 0);
            voice.talk(true);
            worker.step(&ports, 0);
        }
        mixer.mix(&mut block);
        let reference = worker.talker.as_mut().unwrap().render(false).unwrap().unwrap();
        assert!(level(&reference) > 0.1);
        for (sample, frame) in reference.iter().zip(block) {
            assert!((sample - (frame[0] + frame[1]) * 0.5).abs() < 1e-5, "missed {missed}, mute {mute}");
        }
    }
}

#[test]
fn talk_first_press_has_current_render_after_three_seconds_of_idle_playback() {
    use agentengine_audio::{Clip, Mixer, Player};
    let (mut control, mut mixer) = Mixer::new(RATE);
    let mut frames = vec![[0.25; 2]; 3 * RATE as usize];
    frames.extend([[-0.5; 2]; 4 * BLOCK]);
    let tap = control.tap();
    control.play(Player::default(), Clip::generated(RATE, frames).unwrap()).unwrap();
    let voice = crate::tests::manual(Box::new(Sink));
    let counts = Arc::new(Mutex::new(Counts::default()));
    let mic = Counting { counts: counts.clone(), sample: 0., fail: None };
    voice.input(Some(Box::new(mic)), Some(tap), How::default());
    let wire = Wire::default();
    let ports = Ports { controls: &voice.controls, line: &wire };
    let mut sender = crate::CaptureWorker::default();
    let mut block = [[0.; 2]; BLOCK];
    for _ in 0..300 {
        mixer.mix(&mut block);
        sender.step(&ports, 0);
    }
    assert_eq!(counts.lock().unwrap().reads, 0);
    // Interrupt the worker for two more blocks before arming.
    for _ in 0..2 {
        mixer.mix(&mut block);
    }
    let newest = sender.talker.as_mut().unwrap().render(false).unwrap().unwrap();
    assert!(level(&newest) > 0.1);
    for (reference, frame) in newest.iter().zip(block) {
        assert!((reference - (frame[0] + frame[1]) * 0.5).abs() < 1e-5);
    }
    voice.talk(true);
    mixer.mix(&mut block);
    sender.step(&ports, 0);
    assert_eq!(counts.lock().unwrap().reads, 1);
    assert!(wire.packets.lock().unwrap().is_empty());
}

#[test]
fn a_headset_keeps_every_word_over_loud_music() {
    let voice: Vec<f32> = syllables(4).into_iter().map(|s| s * 0.5).collect();
    // Low, loud and without pauses. Nothing of it reaches the microphone.
    let (mut seed, mut low) = (5u32, 0.);
    let music: Vec<f32> = (0..voice.len())
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            low += 0.08 * (4. * (seed as f32 / u32::MAX as f32 - 0.5) - low);
            low
        })
        .collect();
    let talk = |how: How, reference: bool, change: Option<usize>| {
        let mut talk = Talker::new(Box::new(file(&voice)), None, how).unwrap();
        let wire = Wire::default();
        let mut frames = Vec::new();
        for (i, chunk) in music.chunks_exact(BLOCK).enumerate() {
            if change == Some(i) {
                talk.headset(!how.headset);
            }
            talk.advance(true, &wire, Ok(reference.then(|| chunk.try_into().unwrap()))).unwrap();
            if i % 2 == 1 {
                frames.push(level(&talk.frame));
            }
        }
        (frames, wire.packets.lock().unwrap().len())
    };
    let (own, all) = talk(How::default(), false, None);
    let lost = |frames: &[f32], range: std::ops::Range<usize>| {
        let spoken: Vec<_> = range.filter(|&i| own[i] > 0.0178).collect();
        spoken.iter().filter(|&&i| frames[i] < 0.25 * own[i]).count() as f32 / spoken.len() as f32
    };
    let (speakers, _) = talk(How::default(), true, None);
    let (headset, sent) = talk(How { headset: true, ..How::default() }, true, None);
    let (changed, after) = talk(How::default(), true, Some(200));
    assert!(lost(&speakers, 5..200) > 0.9);
    assert_eq!((headset, sent), (own.clone(), all));
    // It takes effect at once.
    assert!(lost(&changed, 5..100) > 0.9);
    assert_eq!(lost(&changed, 105..200), 0.);
    assert!(after >= 95, "{after} packets");
}

#[test]
fn it_talks_while_the_key_is_held_and_in_its_tail() {
    let wire = Wire::default();
    let (mut talk, _) = counted(false, 0.1, None);
    let mut on = Vec::new();
    for i in 0..60 {
        talk.step((10..20).contains(&i), &wire).unwrap();
        on.push(talk.state().talking);
    }
    // At once, and through the 200 ms after the release.
    assert!(!on[9] && on[10..39].iter().all(|on| *on) && !on[41..].contains(&true), "{on:?}");
}

#[test]
fn an_open_microphone_and_one_that_gives_only_zeros_never_ask_for_lower_music() {
    let voice: Vec<f32> = syllables(2).into_iter().map(|s| s * 0.5).collect();
    let wire = Wire::default();
    let mut open = Talker::new(Box::new(file(&voice)), None, How { open: true, ..How::default() }).unwrap();
    let mut spoken = 0;
    for _ in 0..200 {
        open.step(true, &wire).unwrap();
        spoken += usize::from(open.state().speech);
        assert!(!open.state().talking);
    }
    assert!(spoken > 100, "{spoken}");

    let (mut mute, counts) = counted(false, 0., None);
    for _ in 0..200 {
        mute.step(true, &wire).unwrap();
        assert!(!mute.state().talking);
    }
    assert_eq!(counts.lock().unwrap().reads, 200);

    // One that has given sound may pause between words, and a new press begins anew.
    let samples: Vec<f32> = [0.1; 10 * BLOCK].into_iter().chain([0.; 200 * BLOCK]).collect();
    let mut talk = Talker::new(Box::new(file(&samples)), None, How::default()).unwrap();
    let mut on = Vec::new();
    for i in 0..150 {
        talk.step(!(50..100).contains(&i), &wire).unwrap();
        on.push(talk.state().talking);
    }
    assert!(on[..50].iter().all(|on| *on) && !on[75..].contains(&true), "{on:?}");
}

#[test]
fn the_worker_learns_of_the_headset_without_a_new_press() {
    let voice = crate::tests::manual(Box::new(Sink));
    let counts = Arc::new(Mutex::new(Counts::default()));
    voice.input(Some(Box::new(Counting { counts: counts.clone(), sample: 0.1, fail: None })), None, How::default());
    let wire = Wire::default();
    let ports = Ports { controls: &voice.controls, line: &wire };
    let mut worker = crate::CaptureWorker::default();
    voice.talk(true);
    for on in [false, true, false] {
        voice.headset(on);
        worker.step(&ports, 0);
        assert_eq!(worker.talker.as_ref().unwrap().headset, on);
    }
    let counts = counts.lock().unwrap();
    assert_eq!((counts.reads, counts.closes), (3, 0));
}
