//! Only the game thread and the voice worker share the writing ends. The
//! audio callback sees only the lock-free reading end of each live stream.
use super::PLAYERS;
use agentengine_audio::{LiveIn, Source, live};
use agentengine_voice::{Ear, FRAME, RATE};
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

const STEP: usize = FRAME / 2;
/// A 10 ms step plus a full device read, in 48 kHz mono samples.
#[cfg(any(test, feature = "p2p"))]
const RESERVE: usize = FRAME / 2 + 1024;
// A device frame need not be a source frame. At 8 kHz the same 1,024
// device frames draw six times as many 48 kHz samples.
const MAX_BOUND: usize = FRAME / 2 + 1024 * 6;

struct Channel {
    input: LiveIn,
    gain: f32,
    // A device read can consume 128 ms in one call. The decoder still
    // releases one 10 ms block per worker step into that physical FIFO.
    planned: usize,
    overrun: bool,
    levels: Levels,
    #[cfg(not(feature = "packaged"))]
    direct: bool,
    #[cfg(not(feature = "packaged"))]
    via: [Option<agentengine_world::Entity>; 4],
}

/// Short scalar peaks in write order. Silence used to prime the device
/// occupies its own run and cannot turn on a speaking indicator.
#[derive(Default)]
struct Levels {
    bins: VecDeque<(usize, f32)>,
    /// Not yet read by the device.
    waiting: usize,
    /// Read into a hardware callback, but not yet due on the playout clock.
    ready: usize,
    reported: usize,
    peak: f32,
}

impl Levels {
    fn append(&mut self, samples: &[f32]) {
        for block in samples.chunks(RATE as usize / 1000) {
            let peak = block.iter().fold(0f32, |peak, x| peak.max(x.abs()));
            self.bins.push_back((block.len(), peak));
        }
        self.waiting += samples.len();
    }

    fn take(&mut self, mut drained: usize) -> f32 {
        let mut peak = 0f32;
        self.ready -= drained;
        while let Some((count, value)) = self.bins.front_mut() {
            if drained < *count {
                *count -= drained;
                break;
            }
            drained -= *count;
            peak = peak.max(*value);
            self.bins.pop_front();
        }
        peak
    }

    fn heard(&mut self, input: &mut LiveIn, bound: usize) -> f32 {
        let waiting = input.waiting();
        if waiting < self.waiting {
            let silence = input.take_silence();
            if silence != 0 {
                // A cold start follows a gap. Discard any expired meter
                // readings from before it and follow the actual prefix.
                self.take(self.ready);
                self.bins.push_front((silence, 0.));
                self.ready = silence;
            }
        }
        self.ready += self.waiting.saturating_sub(waiting);
        self.waiting = waiting;
        // After a stall, discard expired readings rather than reporting a
        // backlog. One callback can still cover many future worker steps.
        if self.ready > bound {
            self.take(self.ready - bound);
        }
        let due = self.ready.min(STEP - self.reported);
        self.reported += due;
        let peak = self.take(due);
        self.peak = self.peak.max(peak);
        self.peak
    }
}

impl Channel {
    fn clear(&mut self) {
        self.input.clear();
        self.planned = 0;
        self.overrun = false;
        self.levels.bins.clear();
        self.levels.waiting = 0;
        self.levels.ready = 0;
        self.levels.reported = 0;
        self.levels.peak = 0.;
    }
}

#[derive(Clone)]
pub(crate) struct Output {
    channels: Arc<Mutex<[Option<Channel>; PLAYERS]>>,
    bound: Arc<AtomicUsize>,
}

impl Output {
    pub fn new(bound: usize) -> Self {
        Self { channels: Default::default(), bound: Arc::new(AtomicUsize::new(bound.min(MAX_BOUND))) }
    }

    #[cfg(feature = "p2p")]
    pub fn device() -> Self {
        Self::new(RESERVE)
    }

    /// Re-prime at the new hardware rate. The producer and the mixer
    /// controller have separate handles to the same set of channels.
    #[cfg(feature = "p2p")]
    pub fn rate(&self, rate: u32) {
        let bound = FRAME / 2 + (1024 * RATE).div_ceil(rate.max(8000)) as usize;
        if self.bound.load(Ordering::Relaxed) == bound {
            return;
        }
        let mut channels = self.channels.lock().unwrap();
        if self.bound.swap(bound, Ordering::Relaxed) != bound {
            for channel in channels.iter_mut().flatten() {
                channel.clear();
            }
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.channels, &other.channels)
    }

    pub fn source(&self, slot: usize) -> Source {
        let seconds = if self.bound.load(Ordering::Relaxed) == STEP { 0.1 } else { 0.2 };
        let (input, source) = live(RATE, seconds);
        self.remove(slot);
        self.channels.lock().unwrap()[slot] = Some(Channel {
            input,
            gain: 0.,
            planned: 0,
            overrun: false,
            levels: Levels::default(),
            #[cfg(not(feature = "packaged"))]
            direct: false,
            #[cfg(not(feature = "packaged"))]
            via: [None; 4],
        });
        source
    }

    #[cfg(all(test, not(feature = "packaged")))]
    pub fn gain(&self, slot: usize) -> f32 {
        let channels = self.channels.lock().unwrap();
        channels[slot].as_ref().filter(|c| c.input.connected()).map_or(0., |c| c.gain)
    }

    /// Peak due in this playout step after the listener's gain. Neither
    /// oversized callbacks nor repeated queries can advance the clock.
    #[cfg(any(test, not(feature = "packaged")))]
    pub fn audible(&self, slot: usize) -> f32 {
        self.reading(slot).0
    }

    pub fn reading(&self, slot: usize) -> (f32, bool) {
        let mut channels = self.channels.lock().unwrap();
        let Some(channel) = channels[slot].as_mut().filter(|c| c.input.connected()) else { return (0., false) };
        let level = channel.levels.heard(&mut channel.input, self.bound.load(Ordering::Relaxed)) * channel.gain;
        (if level > 1e-6 { level.min(1.) } else { 0. }, channel.overrun)
    }

    /// Physical PCM depth. Device-side startup silence costs no FIFO space.
    #[cfg(test)]
    pub fn queued(&self, slot: u8) -> usize {
        self.channels.lock().unwrap()[usize::from(slot)].as_ref().map_or(0, |c| c.input.waiting())
    }

    pub fn level(&self, slot: usize, gain: f32) {
        if let Some(channel) = &mut self.channels.lock().unwrap()[slot] {
            channel.gain = gain;
        }
    }

    #[cfg(not(feature = "packaged"))]
    pub fn path(&self, slot: usize, direct: bool, via: [Option<agentengine_world::Entity>; 4]) {
        if let Some(channel) = &mut self.channels.lock().unwrap()[slot] {
            channel.direct = direct;
            channel.via = via;
        }
    }

    #[cfg(not(feature = "packaged"))]
    pub fn route(&self, slot: usize) -> (bool, [Option<agentengine_world::Entity>; 4]) {
        let channels = self.channels.lock().unwrap();
        channels[slot].as_ref().map_or((false, [None; 4]), |c| (c.direct, c.via))
    }

    pub fn remove(&self, slot: usize) {
        if let Some(mut channel) = self.channels.lock().unwrap()[slot].take() {
            channel.input.clear();
        }
    }

    fn write(&mut self, speaker: u8, mono: &[f32], last: bool) {
        let mut channels = self.channels.lock().unwrap();
        let Some(Some(channel)) = channels.get_mut(usize::from(speaker)) else { return };
        let bound = self.bound.load(Ordering::Relaxed);
        for _ in 0..2 {
            channel.levels.heard(&mut channel.input, bound);
            if bound > STEP && (last || channel.levels.waiting == 0) {
                // Only the device knows its current callback size. Leave
                // room for one worker step when more speech is expected.
                // A later talkspurt cannot delay an earlier final packet.
                channel.input.reserve(if last { 0 } else { STEP });
            }
            if channel.input.push(mono) == mono.len() {
                if bound > STEP {
                    channel.planned += mono.len();
                }
                channel.levels.append(mono);
                return;
            }
            // After an overrun discard the stale audio and retry once.
            channel.clear();
            channel.overrun = true;
        }
    }
}

impl Ear for Output {
    fn advance(&mut self) {
        let mut channels = self.channels.lock().unwrap();
        let bound = self.bound.load(Ordering::Relaxed);
        for channel in channels.iter_mut().flatten() {
            if bound > STEP && channel.planned == 0 && channel.levels.waiting != 0 {
                channel.input.reserve(0);
            }
            channel.planned = channel.planned.saturating_sub(STEP);
            // The device has read everything again.
            channel.overrun &= channel.levels.waiting != 0;
            channel.levels.reported = 0;
            channel.levels.peak = 0.;
            channel.levels.heard(&mut channel.input, bound);
        }
    }

    fn waiting(&self, speaker: u8) -> usize {
        let device = self.bound.load(Ordering::Relaxed) > STEP;
        self.channels
            .lock()
            .unwrap()
            .get(usize::from(speaker))
            .and_then(Option::as_ref)
            .filter(|c| c.input.connected())
            .map_or(0, |c| if device { c.planned } else { c.input.waiting() })
    }

    fn read_bound(&self, _: u8) -> usize {
        STEP
    }

    fn clear(&mut self, speaker: u8) {
        if let Some(Some(channel)) = self.channels.lock().unwrap().get_mut(usize::from(speaker)) {
            channel.clear();
        }
    }

    fn push(&mut self, speaker: u8, mono: &[f32]) {
        self.write(speaker, mono, false);
    }

    fn push_last(&mut self, speaker: u8, mono: &[f32]) {
        self.write(speaker, mono, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_audio::{Mixer, Player};

    #[cfg(feature = "p2p")]
    mod callbacks {
        use super::*;
        use agentengine_voice::{How, Line, Listener, Packet, Talker, Tone};

        #[derive(Default)]
        struct Queue(Mutex<VecDeque<Packet>>);
        impl Line for Queue {
            fn send(&self, packet: &Packet) -> bool {
                self.0.lock().unwrap().push_back(packet.clone());
                true
            }
            fn next(&self) -> Option<Packet> {
                self.0.lock().unwrap().pop_front()
            }
            fn loss(&self) -> f32 {
                0.
            }
        }

        fn generated() -> agentengine_core::Result<Packet> {
            let wire = Queue::default();
            let mut talker = Talker::new(Box::new(Tone::new(286., 0.75)?), None, How::default())?;
            for _ in 0..8 {
                talker.step(true, &wire)?;
            }
            let mut packet = wire.0.lock().unwrap().pop_back().unwrap();
            packet.speaker = 1;
            Ok(packet)
        }

        #[test]
        fn a_late_first_read_keeps_five_distinct_packets_in_order() -> agentengine_core::Result {
            let (mut controller, mut mixer) = Mixer::new(8_000);
            let mut ear = Output::device();
            ear.rate(8_000);
            let _playing = controller.play(Player::default(), ear.source(1))?;
            let mut empty = [[0.; 2]; 1024];
            mixer.mix(&mut empty);
            assert!(empty.iter().all(|frame| *frame == [0.; 2]));
            // The first packet just missed the 128 ms callback. Each
            // subsequent packet arrives on its own 20 ms deadline.
            let markers = [0.25, -0.5, 0.75, -0.25, 0.5];
            for tick in 0usize..13 {
                ear.advance();
                if tick.is_multiple_of(2) && tick / 2 < markers.len() {
                    ear.push(1, &[markers[tick / 2]; FRAME]);
                }
            }
            let mut frames = [[0.; 2]; 2048];
            for block in frames.chunks_mut(1024) {
                mixer.mix(block);
            }
            let start = frames.iter().position(|s| s[0].abs() > 0.001).unwrap();
            for (packet, expected) in markers.into_iter().enumerate() {
                let sample = frames[start + packet * 160 + 80][0];
                assert!((sample - expected).abs() < 0.01, "packet {packet}: {sample} instead of {expected}");
            }
            assert!(start < 8, "extra delay after the device waited 128 ms: {start} frames");
            Ok(())
        }

        #[test]
        fn variable_starts_preserve_signed_packets_and_a_silent_middle_packet() -> agentengine_core::Result {
            let markers = [0.25, -0.5, 0., -0.25, 0.5];
            for rate in [8_000, 16_000, 44_100, 48_000] {
                let step = rate as usize / 100;
                for size in [step, 1024] {
                    for phase in [0, size / 2, size - 1] {
                        let (mut controller, mut mixer) = Mixer::new(rate);
                        let mut ear = Output::device();
                        ear.rate(rate);
                        let _playing = controller.play(Player::default(), ear.source(1))?;
                        let mut frames = vec![[0.; 2]; size];
                        let mut mixed = vec![0.; phase];
                        for tick in 0usize..32 {
                            ear.advance();
                            if tick.is_multiple_of(2) && tick / 2 < markers.len() {
                                let packet = [markers[tick / 2]; FRAME];
                                if tick / 2 + 1 == markers.len() {
                                    ear.push_last(1, &packet);
                                } else {
                                    ear.push(1, &packet);
                                }
                            }
                            while mixed.len() < (tick + 1) * step {
                                mixer.mix(&mut frames);
                                mixed.extend(frames.iter().map(|s| s[0]));
                            }
                        }
                        let start = mixed.iter().position(|s| s.abs() > 0.001).unwrap();
                        assert!(start <= size + step, "{rate} Hz, {size} frames, phase {phase}: {start}");
                        for (packet, expected) in markers.into_iter().enumerate() {
                            let center = start + (packet * 2 + 1) * step;
                            let middle = &mixed[center - step / 4..center + step / 4];
                            assert!(
                                middle.iter().all(|s| (s - expected).abs() < 0.01),
                                "{rate} Hz, {size} frames, phase {phase}, packet {packet}, center {}",
                                mixed[center]
                            );
                        }
                        assert_eq!((ear.queued(1), ear.reading(1).1), (0, false));
                    }
                }
            }
            Ok(())
        }

        #[test]
        fn a_new_talkspurt_cannot_delay_an_unread_end_marker() -> agentengine_core::Result {
            let (mut controller, mut mixer) = Mixer::new(8_000);
            let mut ear = Output::device();
            ear.rate(8_000);
            let _playing = controller.play(Player::default(), ear.source(1))?;
            ear.push_last(1, &[0.5; FRAME]);
            ear.advance();
            ear.advance();
            ear.push(1, &[-0.5; FRAME]);
            let mut frames = [[0.; 2]; 1024];
            mixer.mix(&mut frames);
            assert!(frames[80][0] > 0.4 && frames[240][0] < -0.4);
            Ok(())
        }

        #[test]
        fn a_final_packet_starts_in_the_first_available_callback_at_every_phase() -> agentengine_core::Result {
            let mut packet = generated()?;
            for rate in [8_000, 16_000, 44_100, 48_000] {
                let step = rate as usize / 100;
                for (size, count) in [(step, 1), (step, 5), (1024, 1), (1024, 5), (2048, 1)] {
                    let mut phases = vec![0, size / 2, (2 * step) % size, (2 * step - 1) % size];
                    phases.sort_unstable();
                    phases.dedup();
                    for phase in phases {
                        let (mut controller, mut mixer) = Mixer::new(rate);
                        let mut ear = Output::device();
                        ear.rate(rate);
                        let _playing = controller.play(Player::default(), ear.source(1))?;
                        let wire = Queue::default();
                        let mut listener = Listener::new();
                        let mut callback = phase;
                        let mut handed = None;
                        let mut mixed = vec![0.; phase];
                        let mut frames = vec![[0.; 2]; size];
                        for tick in 0usize..40 {
                            let now = tick * step;
                            if tick.is_multiple_of(2) && tick / 2 < count {
                                packet.number = (tick / 2) as u16;
                                packet.last = tick / 2 + 1 == count;
                                wire.send(&packet);
                            }
                            listener.step(&wire, &mut ear);
                            if listener.state()[1].decoded != 0 {
                                handed.get_or_insert(now);
                            }
                            while callback < now + step {
                                mixer.mix(&mut frames);
                                mixed.extend(frames.iter().map(|s| s[0]));
                                callback += size;
                            }
                        }
                        let handed = handed.unwrap();
                        let read = phase + handed.saturating_sub(phase).div_ceil(size) * size;
                        let onset = mixed.iter().position(|s| s.abs() > 0.0001).unwrap();
                        assert_eq!(handed, 2 * step);
                        let state = listener.state()[1];
                        assert_eq!((state.decoded, state.lost, state.late, state.filled), (count as u64, 0, 0, 0));
                        assert!(!ear.reading(1).1);
                        if count == 1 {
                            assert!((read..read + step).contains(&onset));
                        }
                        // At 10 ms per callback the full onset fits inside
                        // 40 ms. A wider read can itself exceed that bound.
                        if size == step {
                            assert!(onset <= 4 * step);
                        }
                        assert!(onset <= size + 4 * step);
                        for packet in 0..count {
                            let begin = onset + packet * 2 * step;
                            assert!(
                                mixed[begin..begin + step].iter().any(|s| s.abs() > 0.001),
                                "missing packet {packet}"
                            );
                        }
                        assert!(mixed[onset + (count * 2 + 2) * step..].iter().all(|s| s.abs() < 1e-6));
                    }
                }
            }
            Ok(())
        }

        #[test]
        fn only_the_first_wider_read_may_leave_a_gap_in_continuous_speech() -> agentengine_core::Result {
            const COUNT: u16 = 60;
            let mut packet = generated()?;
            let mut wrong = Vec::new();
            for (rate, blocks, allowed) in [
                (8000, &[1024usize][..], 0),
                (16_000, &[160, 80, 1024, 128], 1),
                (48_000, &[480, 1024, 64, 160], 1),
                (44_100, &[512], 0),
                (48_000, &[512], 0),
                (48_000, &[1024], 0),
                (48_000, &[2048], 0),
                (48_000, &[4096], 0),
            ] {
                let (mut controller, mut mixer) = Mixer::new(rate);
                let mut ear = Output::device();
                ear.rate(rate);
                let _playing = controller.play(Player::default(), ear.source(1))?;
                ear.level(1, 1.);
                let wire = Queue::default();
                let mut listener = Listener::new();
                // Both clocks in device frames. The first read lands a
                // moment after the first block, the others by their sizes.
                let mut read = None;
                let mut calls = 0;
                let mut mixed = Vec::new();
                for tick in 0..2 * COUNT + 32 {
                    let now = u32::from(tick) * rate / 100;
                    while let Some(at) = read.filter(|at| *at < now) {
                        let size = blocks[calls % blocks.len()];
                        let mut frames = vec![[0.; 2]; size];
                        mixer.mix(&mut frames);
                        mixed.extend(frames.iter().map(|frame| frame[0]));
                        read = Some(at + size as u32);
                        calls += 1;
                    }
                    if tick < 2 * COUNT && tick.is_multiple_of(2) {
                        packet.number = tick / 2;
                        packet.last = packet.number + 1 == COUNT;
                        wire.send(&packet);
                    }
                    listener.step(&wire, &mut ear);
                    let state = listener.state()[1];
                    assert_eq!(
                        (state.lost, state.late, state.filled, state.invalid),
                        (0, 0, 0, 0),
                        "{rate} {tick} {state:?}"
                    );
                    if state.decoded != 0 {
                        read.get_or_insert(now);
                    }
                }
                assert_eq!(listener.state()[1].decoded, u64::from(COUNT));
                assert_eq!((ear.queued(1), ear.reading(1).1), (0, false));
                let sound = |s: &f32| s.abs() > 1e-4;
                let first = mixed.iter().position(sound).unwrap();
                let last = mixed.iter().rposition(sound).unwrap();
                // The tone itself crosses zero, but not for half a millisecond.
                let mut gaps = 0;
                let mut silent = 0;
                for sample in &mixed[first..=last] {
                    silent = if sound(sample) { 0 } else { silent + 1 };
                    gaps += usize::from(silent == rate as usize / 2000);
                }
                // All that arrived in time was played, whatever the gap.
                let played = mixed.iter().filter(|s| sound(s)).count();
                let due = usize::from(COUNT) * rate as usize / 50;
                if gaps > allowed || played < due * 97 / 100 {
                    wrong.push(format!("{rate} Hz, {blocks:?}: {gaps} gaps, {played} of {due}"));
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
            Ok(())
        }

        #[test]
        fn steady_reads_run_dry_at_most_once_whatever_their_size_and_phase() -> agentengine_core::Result {
            let mut wrong = Vec::new();
            for (rate, size) in [
                (8000, 1024),
                (16_000, 256),
                (44_100, 441),
                (44_100, 512),
                (48_000, 128),
                (48_000, 480),
                (48_000, 512),
                (48_000, 1024),
                (48_000, 2048),
                (48_000, 4096),
            ] {
                let step = rate / 100;
                for phase in [1, step / 2, step - 1, step + 1, 2 * step - 1] {
                    let (mut controller, mut mixer) = Mixer::new(rate);
                    let mut ear = Output::device();
                    ear.rate(rate);
                    let _playing = controller.play(Player::default(), ear.source(1))?;
                    let mut frames = vec![[0.; 2]; size as usize];
                    let mut mixed = Vec::new();
                    let mut read = phase;
                    // Three seconds, so that the two clocks drift through each other.
                    for tick in 0..300 {
                        while read < tick * step {
                            mixer.mix(&mut frames);
                            mixed.extend(frames.iter().map(|s| s[0]));
                            read += size;
                        }
                        ear.advance();
                        if tick % 2 == 0 {
                            ear.push(1, &[0.5; FRAME]);
                        }
                    }
                    let full = |s: &f32| *s > 0.499;
                    let first = mixed.iter().position(full).unwrap();
                    let gaps = mixed[first..].windows(2).filter(|s| full(&s[0]) && !full(&s[1])).count();
                    // A read as long as a step always finds the next block.
                    let allowed = usize::from(size != step);
                    if gaps > allowed || ear.reading(1).1 {
                        wrong.push(format!("{rate} Hz, {size} frames, phase {phase}: {gaps} gaps"));
                    }
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
            Ok(())
        }

        #[test]
        fn a_wide_callback_releases_its_meter_in_playout_order() -> agentengine_core::Result {
            let (mut controller, mut mixer) = Mixer::new(8_000);
            let mut ear = Output::device();
            ear.rate(8_000);
            let _playing = controller.play(Player::default(), ear.source(1))?;
            ear.level(1, 1.);
            ear.push(1, &[0.5; FRAME]);
            let mut frames = [[0.; 2]; 1024];
            mixer.mix(&mut frames);
            assert!(frames[1023][0] > 0.1);
            // The block ends in speech, but its first 118 ms are silence.
            for _ in 0..11 {
                assert_eq!(ear.audible(1), 0.);
                assert_eq!(ear.audible(1), 0.);
                ear.advance();
            }
            assert_eq!(ear.audible(1), 0.5);
            ear.clear(1);
            for _ in 0..3 {
                ear.advance();
                assert_eq!(ear.audible(1), 0.);
            }
            Ok(())
        }

        #[test]
        fn a_final_packet_lights_the_meter_on_its_first_read_and_clears_on_reuse() -> agentengine_core::Result {
            let (mut controller, mut mixer) = Mixer::new(16_000);
            let mut ear = Output::device();
            ear.rate(16_000);
            let _playing = controller.play(Player::default(), ear.source(1))?;
            ear.level(1, 0.5);
            let wire = Queue::default();
            let mut listener = Listener::new();
            let mut packet = generated()?;
            packet.last = true;
            wire.send(&packet);
            let mut audible = 0;
            for _ in 0..16 {
                listener.step(&wire, &mut ear);
                let mut frames = [[0.; 2]; 160];
                mixer.mix(&mut frames);
                let peak = ear.audible(1);
                if peak > 0. {
                    assert!(peak <= 0.5 && frames.iter().any(|frame| frame[0].abs() > 0.001));
                    audible += 1;
                } else if audible == 0 {
                    assert!(frames.iter().all(|frame| frame[0].abs() <= 0.001));
                }
            }
            assert!(audible >= 2);
            assert_eq!(ear.audible(1), 0.);
            for reset in [false, true] {
                ear.push(1, &[0.5; FRAME]);
                assert_eq!((ear.queued(1), ear.waiting(1)), (FRAME, FRAME));
                if reset {
                    listener.reset(1);
                } else {
                    listener.set(1, 0.);
                }
                listener.step(&wire, &mut ear);
                assert_eq!((ear.queued(1), ear.waiting(1), ear.audible(1)), (0, 0, 0.));
                let mut frames = [[0.; 2]; 2048];
                mixer.mix(&mut frames);
                assert!(frames.iter().all(|&frame| frame == [0.; 2]));
                listener.set(1, 1.);
                listener.step(&wire, &mut ear);
            }
            Ok(())
        }
    }

    #[test]
    fn a_cold_stream_covers_an_immediate_large_read_and_mute_clears_the_remainder() -> agentengine_core::Result {
        let (mut controller, mut mixer) = Mixer::new(RATE);
        let mut out = Output::new(RESERVE);
        let _playing = controller.play(Player::default(), out.source(1))?;
        out.push(1, &[0.5; FRAME]);
        assert_eq!(out.queued(1), FRAME);
        let mut first = [[0.; 2]; 1024];
        mixer.mix(&mut first);
        assert!(first[..RESERVE - FRAME].iter().all(|s| *s == [0.; 2]));
        assert!(first[1023][0] > 0.25);
        assert_eq!(out.queued(1), FRAME / 2);
        out.push(1, &[0.5; FRAME]);
        mixer.mix(&mut first);
        assert!(first.iter().all(|s| s[0] > 0.25));
        out.clear(1);
        assert_eq!(out.queued(1), 0);
        mixer.mix(&mut first);
        assert!(first.iter().all(|s| *s == [0.; 2]));
        Ok(())
    }

    #[test]
    #[cfg(feature = "p2p")]
    fn a_low_rate_callback_drains_source_samples_at_the_device_ratio() -> agentengine_core::Result {
        for rate in [16_000, 8_000] {
            let (mut controller, mut mixer) = Mixer::new(rate);
            let mut out = Output::device();
            out.clone().rate(rate);
            let _playing = controller.play(Player::default(), out.source(1))?;
            let read = 1024 * (RATE / rate) as usize;
            assert_eq!(out.bound.load(Ordering::Relaxed), read + FRAME / 2);
            out.push(1, &[0.5; FRAME]);
            assert_eq!(out.queued(1), FRAME);
            let mut first = [[0.; 2]; 1024];
            mixer.mix(&mut first);
            assert!(first[1023][0] > 0.1);
            assert!(out.queued(1).abs_diff(FRAME / 2) <= 6);
            out.rate(RATE);
            assert_eq!(out.queued(1), 0);
            assert_eq!(out.bound.load(Ordering::Relaxed), RESERVE);
        }
        Ok(())
    }

    /// The clocks of the worker and the device differ by 1 %, a hundred times
    /// more than those of real devices.
    #[cfg(feature = "p2p")]
    #[test]
    fn a_slower_device_overflows_in_long_speech_and_the_report_ends_with_it() -> agentengine_core::Result {
        let (mut controller, mut mixer) = Mixer::new(RATE);
        let mut out = Output::device();
        let _playing = controller.play(Player::default(), out.source(2))?;
        let mut steps = 0;
        while !out.reading(2).1 {
            out.advance();
            out.push(2, &[0.5; STEP]);
            mixer.mix(&mut [[0.; 2]; STEP - 5]);
            steps += 1;
            assert!(steps < 3000);
        }
        assert!(steps > 1000, "{steps}");
        out.push_last(2, &[0.5; STEP]);
        for _ in 0..30 {
            out.advance();
            mixer.mix(&mut [[0.; 2]; STEP]);
        }
        assert_eq!(out.reading(2), (0., false));
        Ok(())
    }

    #[test]
    fn an_overrun_keeps_only_the_newest_speech() -> agentengine_core::Result {
        let (mut controller, mut mixer) = Mixer::new(RATE);
        let mut out = Output::new(FRAME / 2);
        let _playing = controller.play(Player::default(), out.source(2))?;
        for _ in 0..5 {
            out.push(2, &[0.5; FRAME]);
        }
        out.push(2, &[-0.5; FRAME]);
        assert_eq!(out.waiting(2), FRAME);
        assert!(out.reading(2).1);
        let mut read = [[0.; 2]; FRAME];
        mixer.mix(&mut read);
        assert!(read.iter().all(|s| s[0] <= 0.) && read[FRAME - 1][0] < -0.25);
        out.clear(2);
        assert_eq!(out.reading(2), (0., false));
        Ok(())
    }
}
