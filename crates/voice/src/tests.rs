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
    fn clear(&self, speaker: u8, discarded: &mut dyn FnMut(Packet)) {
        let mut packets = self.packets.lock().unwrap();
        let (old, keep) = packets.drain(..).partition::<VecDeque<_>, _>(|p| p.speaker == speaker);
        *packets = keep;
        drop(packets);
        for packet in old {
            discarded(packet);
        }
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

pub(super) fn manual(ear: Box<dyn Ear>) -> Voice {
    manual_line(ear, Arc::new(Wire::default()))
}

fn manual_line(ear: Box<dyn Ear>, line: Arc<dyn Line>) -> Voice {
    let input = Input { mic: None, tap: None, how: How::default() };
    let incoming = Arc::new(Mutex::new(Incoming::new(line)));
    Voice { controls: Arc::new(Mutex::new(Controls::new(input, ear))), incoming, worker: None }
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
    let open = How { open: true, ..How::default() };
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
fn a_game_that_stands_still_closes_the_gate_after_a_second() {
    for open in [false, true] {
        let ear = Box::new(Output(mpsc::channel().0));
        let mut gate = Controls::new(Input { mic: None, tap: None, how: How { open, ..How::default() } }, ear);
        gate.input = None;
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        gate.talk(true, at(0));
        assert!(gate.authorized(at(300)) && gate.authorized(at(999)) && !gate.authorized(at(1000)));
        gate.alive(at(300));
        assert!(gate.authorized(at(1299)));
        // What the device has recorded meanwhile is thrown away first.
        gate.alive(at(1300));
        assert!(std::mem::take(&mut gate.discard));
        assert_eq!(gate.authorized(at(1300)), open);
        gate.talk(false, at(1400));
        gate.talk(true, at(1500));
        assert!(gate.authorized(at(1500)));
    }
}

/// The game thread stands still with the key down.
#[test]
fn a_game_that_stands_still_does_not_keep_the_microphone_open() -> Result {
    let (wire, _ticks, ear, _samples) = devices();
    let (mic, read, _gone) = source(false);
    let voice = Voice::start(Some(mic), wire, ear, None, How::default())?;
    voice.talk(true);
    read.recv_timeout(TIMEOUT).unwrap();
    thread::sleep(ALIVE + Duration::from_millis(50));
    while read.try_recv().is_ok() {}
    assert!(read.recv_timeout(Duration::from_millis(100)).is_err());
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
fn worker_forwards_the_final_audio_only_while_the_slot_stays_open() {
    #[derive(Debug, PartialEq)]
    enum Event {
        Advance,
        More(u8),
        Last(u8, usize),
    }
    struct Watch(Sender<Event>);
    impl Ear for Watch {
        fn advance(&mut self) {
            self.0.send(Event::Advance).unwrap();
        }
        fn push(&mut self, speaker: u8, _: &[f32]) {
            self.0.send(Event::More(speaker)).unwrap();
        }
        fn push_last(&mut self, speaker: u8, mono: &[f32]) {
            self.0.send(Event::Last(speaker, mono.len())).unwrap();
        }
        fn waiting(&self, _: u8) -> usize {
            0
        }
    }
    let (sender, events) = mpsc::channel();
    let voice = manual(Box::new(Watch(sender)));
    let wire = Wire::default();
    let mut ports = Ports { controls: &voice.controls, line: &wire };
    let mut listener = Listener::new();
    wire.offer(packets(1, false).pop().unwrap());
    for _ in 0..3 {
        listener.step(&wire, &mut ports);
    }
    assert_eq!(
        events.try_iter().collect::<Vec<_>>(),
        [Event::Advance, Event::Advance, Event::Advance, Event::Last(0, FRAME)]
    );

    // The worker may have decoded a final packet before the control
    // change. Its handoff must observe the same gate as ordinary audio.
    voice.set(0, 0.);
    voice.set(0, 1.);
    voice.reset(2);
    ports.push_last(0, &[0.5]);
    ports.push_last(2, &[0.5]);
    ports.push_last(3, &[0.5]);
    voice.controls.lock().unwrap().stop = true;
    ports.push_last(3, &[0.5]);
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [Event::Last(3, 1)]);
}

#[test]
fn a_control_change_during_codec_work_discards_the_old_output_in_both_directions() {
    let (wire, _, ear, samples) = devices();
    // Hold the worker between taking the commands and handing off its results.
    let voice = manual(ear);
    voice.controls.lock().unwrap().input = None;
    voice.talk(true);
    let mut ports = Ports { controls: &voice.controls, line: wire.as_ref() };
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
        let voice = Voice::start(Some(mic), wire.clone(), ear, None, How { open: true, ..How::default() })?;
        voice.reset(u8::MAX);
        voice.set(8, f32::NAN);
        drop(voice);
        gone.try_recv().unwrap();
        assert!(read.try_recv().is_err());
        assert_eq!(Arc::strong_count(&wire), 1);
    }
    Ok(())
}

#[test]
fn disabling_input_while_the_listener_is_busy_cancels_the_first_read() {
    struct Paused {
        entered: Sender<()>,
        resume: Mutex<Option<Receiver<()>>>,
    }
    impl Line for Paused {
        fn send(&self, _: &Packet) -> bool {
            false
        }
        fn loss(&self) -> f32 {
            0.
        }
        fn next(&self) -> Option<Packet> {
            if let Some(ready) = self.resume.lock().unwrap().take() {
                self.entered.send(()).unwrap();
                ready.recv_timeout(TIMEOUT).unwrap();
            }
            None
        }
    }

    let (_, _, ear, _) = devices();
    let (mic, read, gone) = source(false);
    let (entered, paused) = mpsc::channel();
    let (resume, ready) = mpsc::channel();
    let line = Paused { entered, resume: Mutex::new(Some(ready)) };
    let mut voice = manual_line(ear, Arc::new(line));
    voice.input(Some(mic), None, How::default());
    voice.talk(true);
    let controls = voice.controls.clone();
    let incoming = voice.incoming.clone();
    voice.worker = Some(thread::spawn(move || run(&controls, &incoming)));
    paused.recv_timeout(TIMEOUT).unwrap();
    voice.input(None, None, How::default());
    resume.send(()).unwrap();
    gone.recv_timeout(TIMEOUT).unwrap();
    assert!(read.try_recv().is_err());
}

#[test]
fn a_release_deadline_expires_even_when_the_worker_has_not_stepped() {
    let (wire, _, ear, _) = devices();
    let voice = manual(ear);
    let (mic, read, _) = source(false);
    voice.input(Some(mic), None, How::default());
    let ports = Ports { controls: &voice.controls, line: wire.as_ref() };
    let mut sender = CaptureWorker::default();
    voice.talk(true);
    sender.step(&ports, 0);
    read.try_recv().unwrap();
    let released = Instant::now() - TAIL;
    {
        let mut controls = voice.controls.lock().unwrap();
        controls.talk(false, released);
        controls.talk(false, released + STEP);
        assert!(controls.authorized(released + TAIL - STEP));
        assert!(!controls.authorized(released + TAIL));
    }
    assert!(!ports.send(&packets(1, false)[0]));
    sender.step(&ports, 0);
    assert!(read.try_recv().is_err());
    assert_eq!(sender.talker.as_ref().unwrap().state().level, 0.);
    assert_eq!(wire.sent.load(Ordering::Relaxed), 0);
}

#[test]
fn a_press_after_a_missed_release_discards_the_old_input_first() {
    struct Logged(Sender<&'static str>);
    impl Mic for Logged {
        fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
            self.0.send("read").unwrap();
            mono.fill(0.2);
            Ok(mono.len())
        }
        fn close(&mut self) {
            let _ = self.0.send("close");
        }
    }
    let (wire, _, ear, _) = devices();
    let voice = manual(ear);
    let (events, log) = mpsc::channel();
    voice.input(Some(Box::new(Logged(events))), None, How::default());
    let ports = Ports { controls: &voice.controls, line: wire.as_ref() };
    let mut sender = CaptureWorker::default();
    voice.talk(true);
    sender.step(&ports, 0);
    voice.controls.lock().unwrap().talk(false, Instant::now() - TAIL);
    voice.talk(true);
    sender.step(&ports, 24);
    assert_eq!(log.try_iter().collect::<Vec<_>>(), ["read", "close", "read"]);
}

#[test]
fn packet_time_survives_replacement_silence_and_missed_deadlines() {
    struct Log(Mutex<Vec<Packet>>);
    impl Line for Log {
        fn send(&self, packet: &Packet) -> bool {
            self.0.lock().unwrap().push(packet.clone());
            true
        }
        fn next(&self) -> Option<Packet> {
            None
        }
        fn loss(&self) -> f32 {
            0.
        }
    }
    let (wire, _, ear, _) = devices();
    let voice = manual(ear);
    let log = Log(Mutex::default());
    let ports = Ports { controls: &voice.controls, line: &log };
    let mut sender = CaptureWorker::default();
    let change = |hz| {
        voice.input(Some(Box::new(Tone::new(hz, 0.25).unwrap())), None, How::default());
        voice.talk(true);
    };
    change(440.);
    for _ in 0..200 {
        sender.step(&ports, 0);
    }
    change(520.);
    sender.step(&ports, 0);
    sender.step(&ports, 0);
    sender.step(&ports, 8);
    sender.step(&ports, 0);
    voice.input(None, None, How::default());
    sender.step(&ports, 3);
    change(700.);
    sender.step(&ports, 0);
    sender.step(&ports, 0);
    let packets = log.0.into_inner().unwrap();
    assert_eq!(packets.len(), 103);
    assert_eq!(packets[99..].iter().map(|p| p.number).collect::<Vec<_>>(), [99, 100, 105, 108]);
    // The receiver must accept the very first new packet, including after
    // more than 64 packets of history from the previous microphone.
    let mut listener = Listener::new();
    let mut ear = Output(mpsc::channel().0);
    for p in &packets[..101] {
        wire.offer(p.clone());
        listener.step(wire.as_ref(), &mut ear);
        listener.step(wire.as_ref(), &mut ear);
    }
    assert_eq!(listener.state()[0].received, 101);
    let start = Instant::now();
    let mut next = start;
    assert_eq!(due(&mut next, start), 1);
    assert_eq!(due(&mut next, start + Duration::from_millis(87)), 8);
    assert_eq!(next, start + Duration::from_millis(90));
    assert_eq!(due(&mut next, start + Duration::from_millis(89)), 0);
}

#[test]
fn muting_a_replacement_survives_every_worker_boundary() {
    let packet = packets(1, false).pop().unwrap();
    for boundaries in 0..16 {
        let (wire, _, ear, samples) = devices();
        let voice = manual_line(ear, wire.clone());
        let mut listener = Listener::new();
        let mut ports = Ports { controls: &voice.controls, line: wire.as_ref() };
        let mut step = || {
            voice.controls.lock().unwrap().clear = 0;
            voice.incoming.lock().unwrap().receive(&mut listener, &mut ports);
            listener.play(&mut ports);
        };
        let offer = |number| wire.offer(Packet { number, ..packet.clone() });
        offer(1200);
        voice.reset(0);
        if boundaries & 1 != 0 {
            step();
        }
        voice.set(0, 1.);
        if boundaries & 2 != 0 {
            step();
        }
        offer(10);
        if boundaries & 4 != 0 {
            step();
        }
        voice.set(0, 0.);
        if boundaries & 8 != 0 {
            step();
        }
        voice.set(0, 1.);
        step();
        offer(10);
        for _ in 0..4 {
            step();
        }
        assert!(samples.try_recv().is_err(), "replayed with boundaries {boundaries:04b}");
        offer(11);
        for _ in 0..4 {
            step();
        }
        assert_eq!(samples.try_recv().unwrap().1.len(), FRAME);
    }
}

#[test]
fn a_quick_mute_flushes_both_adapters_without_marking_a_slot_as_reused() {
    let (wire, _, ear, _) = devices();
    let voice = manual_line(ear, wire.clone());
    let mut p = packets(1, false).pop().unwrap();
    for slot in [2, 3, 4] {
        let number = if slot == 2 { 10 } else { 1200 };
        wire.offer(Packet { speaker: slot, number, ..p.clone() });
    }
    voice.set(2, 0.);
    voice.set(2, 0.75);
    voice.set(3, 0.);
    voice.reset(3);
    voice.set(3, 1.);
    voice.reset(4);
    voice.set(4, 1.);
    wire.offer(Packet { speaker: 4, number: 10, ..p.clone() });
    voice.set(4, 0.);
    voice.set(4, 0.5);
    let mut listener = Listener::new();
    // The third slot's first packet can arrive before the worker runs.
    wire.offer(Packet { speaker: 3, number: 0, ..p.clone() });
    let mut ear = Output(mpsc::channel().0);
    voice.incoming.lock().unwrap().receive(&mut listener, &mut ear);
    listener.play(&mut ear);
    assert_eq!(listener.state()[3].received, 1);
    p.number = 10;
    for slot in [2, 4] {
        assert_eq!(listener.state()[slot].received, 0);
        p.speaker = slot as u8;
        wire.offer(p.clone());
    }
    listener.step(wire.as_ref(), &mut ear);
    // Slot 3 flushed a previous occupant. Slot 4 muted its replacement.
    assert_eq!(listener.state()[4].received, 0);
    assert_eq!(listener.state()[2].received, 0);
    assert_eq!(listener.state()[3].received, 1);
    p.number += 1;
    wire.offer(p.clone());
    p.speaker = 2;
    wire.offer(p);
    listener.step(wire.as_ref(), &mut ear);
    assert_eq!(listener.state()[4].received, 1);
    assert_eq!(listener.state()[2].received, 1);
}
