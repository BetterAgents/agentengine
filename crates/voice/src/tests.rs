//! Hardware-free fixtures shared by the worker and playout tests.
use super::*;
use opus_pure::{Application, Bandwidth, OpusEncoder, Signal};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};

pub(super) fn packets(count: usize, fec: bool) -> Vec<Packet> {
    let mut encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip).unwrap();
    encoder.bitrate_bps = 24_000;
    encoder.complexity = 5;
    encoder.signal_type = Some(Signal::Voice);
    encoder.force_bandwidth = Some(Bandwidth::Wideband);
    encoder.use_inband_fec = fec;
    encoder.packet_loss_perc = 12;
    let mut phase = 0f32;
    (0..count)
        .map(|index| {
            let mut input = [0.; FRAME];
            for sample in &mut input {
                phase += std::f32::consts::TAU * (165. + 32. * (index as f32 * 0.21).sin()) / RATE as f32;
                phase %= std::f32::consts::TAU;
                *sample = 0.26 * phase.sin() + 0.1 * (2. * phase).sin() + 0.05 * (5. * phase).sin();
            }
            let mut bytes = [0; 250];
            let size = encoder.encode(&input, FRAME, &mut bytes).unwrap();
            Packet {
                speaker: 0,
                level: 8,
                last: index + 1 == count,
                number: index as u16,
                data: bytes[..size].to_vec(),
            }
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Wire {
    packets: Mutex<VecDeque<Packet>>,
    ticks: Option<Sender<Instant>>,
    sent: AtomicUsize,
}

impl Wire {
    pub(super) fn offer(&self, packet: Packet) {
        self.packets.lock().unwrap().push_back(packet);
    }
}

impl Line for Wire {
    fn next(&self) -> Option<Packet> {
        let packet = self.packets.lock().unwrap().pop_front();
        if packet.is_none()
            && let Some(ticks) = &self.ticks
        {
            let _ = ticks.send(Instant::now());
        }
        packet
    }
    fn send(&self, _: &Packet) -> bool {
        self.sent.fetch_add(1, Ordering::Relaxed);
        true
    }
    fn loss(&self) -> f32 {
        0.
    }
    fn clear(&self, speaker: u8) {
        self.packets.lock().unwrap().retain(|p| p.speaker != speaker);
    }
}

const TIMEOUT: Duration = Duration::from_secs(5);

struct Output(Sender<(u8, Vec<f32>)>);

impl Ear for Output {
    fn push(&mut self, speaker: u8, mono: &[f32]) {
        let _ = self.0.send((speaker, mono.to_vec()));
    }
    fn waiting(&self, _: u8) -> usize {
        0
    }
}

fn devices() -> (Arc<Wire>, Receiver<Instant>, Box<dyn Ear>, Receiver<(u8, Vec<f32>)>) {
    let (clock, ticks) = mpsc::channel();
    let (output, samples) = mpsc::channel();
    (Arc::new(Wire { ticks: Some(clock), ..Wire::default() }), ticks, Box::new(Output(output)), samples)
}

#[test]
fn starting_needs_no_device() -> Result {
    assert_eq!(FRAME * 50, RATE as usize);
    let (wire, ticks, ear, samples) = devices();
    for mut packet in packets(12, false) {
        packet.speaker = 7;
        wire.offer(packet);
    }
    let voice = Voice::start(None, wire.clone(), ear, None, How::default())?;
    // The game does no work for over 300 ms. The worker must keep its own cadence.
    let first = ticks.recv_timeout(TIMEOUT).unwrap();
    let mut last = first;
    for _ in 0..34 {
        last = ticks.recv_timeout(TIMEOUT).unwrap();
    }
    assert!(last.duration_since(first) >= Duration::from_millis(290));
    let (speaker, pcm) = samples.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(speaker, 7);
    assert!(pcm.iter().any(|v| v.abs() > 0.01));
    assert_eq!(voice.state().level, 0.);
    assert_eq!(wire.sent.load(Ordering::Relaxed), 0);
    assert!(voice.state().fault.is_none());
    drop(voice);
    assert_eq!(Arc::strong_count(&wire), 1);
    Ok(())
}

struct Source {
    reads: Sender<()>,
    dropped: Sender<()>,
    refused: bool,
}

impl Mic for Source {
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        let _ = self.reads.send(());
        if self.refused {
            return Err(Fault::new("microphone permission refused").fix("enable the microphone or listen only"));
        }
        mono.fill(0.);
        Ok(mono.len())
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.dropped.send(());
    }
}

fn source(refused: bool) -> (Box<dyn Mic>, Receiver<()>, Receiver<()>) {
    let (reads, read) = mpsc::channel();
    let (dropped, gone) = mpsc::channel();
    (Box::new(Source { reads, dropped, refused }), read, gone)
}

#[test]
fn refused_input_does_not_stop_listening_and_replacement_needs_a_new_press() -> Result {
    let (wire, ticks, ear, samples) = devices();
    let (mic, read, gone) = source(true);
    let open = How { open: true };
    let voice = Voice::start(Some(mic), wire.clone(), ear, None, open)?;
    for _ in 0..3 {
        ticks.recv_timeout(TIMEOUT).unwrap();
    }
    assert!(read.try_recv().is_err());
    voice.talk(true);
    read.recv_timeout(TIMEOUT).unwrap();
    wire.offer(packets(1, false).pop().unwrap());
    let (_, pcm) = samples.recv_timeout(TIMEOUT).unwrap();
    assert!(pcm.iter().any(|v| v.abs() > 0.01));
    assert!(voice.state().fault.is_some_and(|problem| !problem.cause.is_empty() && !problem.fix.is_empty()));

    let (new, reads, dropped) = source(false);
    voice.input(Some(new), None, open);
    gone.recv_timeout(TIMEOUT).unwrap();
    assert!(reads.recv_timeout(Duration::from_millis(40)).is_err());
    voice.talk(true);
    reads.recv_timeout(TIMEOUT).unwrap();
    voice.input(None, None, How::default());
    dropped.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(voice.state().level, 0.);
    assert!(voice.state().fault.is_none());
    Ok(())
}

#[test]
fn mute_and_leave_stay_silent_as_packets_keep_arriving() -> Result {
    let (wire, _, ear, samples) = devices();
    let voice = Voice::start(None, wire.clone(), ear, None, How::default())?;
    let mut packet = packets(1, false).pop().unwrap();
    packet.speaker = 2;
    wire.offer(packet.clone());
    assert_eq!(samples.recv_timeout(TIMEOUT).unwrap().0, 2);
    voice.set(2, 0.);
    assert_eq!(voice.state().speakers[2], Speaker::default());
    wire.offer(packet.clone());
    assert!(samples.recv_timeout(Duration::from_millis(60)).is_err());
    voice.reset(2);
    voice.set(2, 1.);
    voice.reset(2);
    wire.offer(packet);
    assert!(samples.recv_timeout(Duration::from_millis(60)).is_err());
    assert_eq!(voice.state().speakers[2], Speaker::default());
    Ok(())
}

#[test]
fn a_control_change_during_codec_work_discards_the_old_output_in_both_directions() {
    let (wire, _, ear, samples) = devices();
    let controls = Arc::new(Mutex::new(Controls {
        input: None,
        held: true,
        volume: [1.; 8],
        clear: 0,
        stop: false,
        state: State::default(),
        ear,
    }));
    // Hold the worker between taking the commands and handing off its results.
    let voice = Voice { controls: controls.clone(), worker: None };
    let mut ports = Ports { controls: &controls, line: wire.as_ref() };
    voice.set(1, 0.);
    voice.set(1, 1.);
    ports.push(1, &[0.75]);
    ports.push(2, &[0.5]);
    assert_eq!(samples.try_recv().unwrap(), (2, vec![0.5]));
    assert!(samples.try_recv().is_err());
    voice.input(None, None, How::default());
    let packet = Packet { speaker: 1, level: 2, number: 3, last: false, data: vec![193, 184, 143] };
    assert!(!ports.send(&packet));
    assert_eq!(wire.sent.load(Ordering::Relaxed), 0);
    assert!(!format!("{packet:?}").contains("193"));
}

#[test]
fn rapid_start_and_drop_joins_each_worker_without_arming_capture() -> Result {
    for _ in 0..20 {
        let (wire, _, ear, _) = devices();
        let (mic, read, gone) = source(false);
        let voice = Voice::start(Some(mic), wire.clone(), ear, None, How { open: true })?;
        voice.reset(u8::MAX);
        voice.set(8, f32::NAN);
        drop(voice);
        gone.try_recv().unwrap();
        assert!(read.try_recv().is_err());
        assert_eq!(Arc::strong_count(&wire), 1);
    }
    Ok(())
}
