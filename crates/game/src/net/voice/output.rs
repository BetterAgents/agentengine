//! Only the game thread and the voice worker share the writing ends. The
//! audio callback sees only the lock-free reading end of each live stream.
use super::PLAYERS;
use agentengine_audio::{LiveIn, Reverb, Source, live_room};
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
const PRIME: [f32; MAX_BOUND - FRAME] = [0.; MAX_BOUND - FRAME];

struct Channel {
    input: LiveIn,
    gain: f32,
    // A device read can consume 128 ms in one call. The decoder still
    // releases one 10 ms block per worker step into that physical FIFO.
    planned: usize,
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
    fn append(&mut self, silence: usize, samples: &[f32]) {
        if silence > 0 {
            self.bins.push_back((silence, 0.));
        }
        for block in samples.chunks(RATE as usize / 1000) {
            let peak = block.iter().fold(0f32, |peak, x| peak.max(x.abs()));
            self.bins.push_back((block.len(), peak));
        }
        self.waiting += silence + samples.len();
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

    fn heard(&mut self, waiting: usize, bound: usize) -> f32 {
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
        let (input, source) = live_room(RATE, seconds);
        self.remove(slot);
        self.channels.lock().unwrap()[slot] = Some(Channel {
            input,
            gain: 0.,
            planned: 0,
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
    pub fn audible(&self, slot: usize) -> f32 {
        let mut channels = self.channels.lock().unwrap();
        let Some(channel) = channels[slot].as_mut().filter(|c| c.input.connected()) else { return 0. };
        let level = channel.levels.heard(channel.input.waiting(), self.bound.load(Ordering::Relaxed)) * channel.gain;
        if level > 1e-6 { level.min(1.) } else { 0. }
    }

    /// Physical FIFO depth, including the hardware reserve.
    #[cfg(test)]
    pub fn queued(&self, slot: u8) -> usize {
        self.channels.lock().unwrap()[usize::from(slot)].as_ref().map_or(0, |c| c.input.waiting())
    }

    pub fn level(&self, slot: usize, gain: f32) {
        if let Some(channel) = &mut self.channels.lock().unwrap()[slot] {
            channel.gain = gain;
        }
    }

    pub fn room(&self, slot: usize, room: Option<Reverb>, send: f32) {
        if let Some(channel) = &mut self.channels.lock().unwrap()[slot]
            && channel.input.room(room, send).is_err()
        {
            // An unusable room must not leave a previous room active.
            let _ = channel.input.room(None, 0.);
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
}

impl Ear for Output {
    fn advance(&mut self) {
        for channel in self.channels.lock().unwrap().iter_mut().flatten() {
            channel.planned = channel.planned.saturating_sub(STEP);
            channel.levels.reported = 0;
            channel.levels.peak = 0.;
            channel.levels.heard(channel.input.waiting(), self.bound.load(Ordering::Relaxed));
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
        let mut channels = self.channels.lock().unwrap();
        let Some(Some(channel)) = channels.get_mut(usize::from(speaker)) else { return };
        // Only the hardware FIFO needs the cold-start reserve. Including
        // it in the decoder's bound would request future packets as soon
        // as a large, infrequent callback drains it.
        let bound = self.bound.load(Ordering::Relaxed);
        let prime = &PRIME[..bound.saturating_sub(FRAME)];
        for _ in 0..2 {
            let queued = channel.input.waiting();
            channel.levels.heard(queued, bound);
            let silence = if queued == 0 { prime } else { &[] };
            if channel.input.push(silence) == silence.len() && channel.input.push(mono) == mono.len() {
                if bound > STEP {
                    channel.planned += mono.len();
                }
                channel.levels.append(silence.len(), mono);
                return;
            }
            // After an overrun discard the stale audio and retry once.
            channel.clear();
        }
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
            for tick in 0..13 {
                ear.advance();
                if tick % 2 == 0 && tick / 2 < markers.len() {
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
        fn a_final_packet_starts_in_the_first_available_callback_at_every_phase() -> agentengine_core::Result {
            let mut packet = generated()?;
            packet.last = true;
            for rate in [8_000, 16_000, 44_100, 48_000] {
                let step = rate as usize / 100;
                for size in [step, 1024] {
                    for phase in [0, size / 2, size - 1] {
                        let (mut controller, mut mixer) = Mixer::new(rate);
                        let mut ear = Output::device();
                        ear.rate(rate);
                        let _playing = controller.play(Player::default(), ear.source(1))?;
                        let wire = Queue::default();
                        wire.send(&packet);
                        let mut listener = Listener::new();
                        let mut callback = phase;
                        let mut handed = None;
                        let mut onset = None;
                        let mut frames = vec![[0.; 2]; size];
                        for tick in 0..40 {
                            let now = tick * step;
                            listener.step(&wire, &mut ear);
                            if listener.state()[1].decoded != 0 {
                                handed.get_or_insert(now);
                            }
                            while callback < now + step {
                                mixer.mix(&mut frames);
                                if let Some(i) = frames.iter().position(|f| f[0].abs() > 0.0001) {
                                    onset.get_or_insert(callback + i);
                                }
                                callback += size;
                            }
                        }
                        let handed = handed.unwrap();
                        let read = phase + handed.saturating_sub(phase).div_ceil(size) * size;
                        let onset = onset.unwrap();
                        let ms = |n: usize| 1000. * n as f64 / f64::from(rate);
                        eprintln!(
                            "{rate} Hz, {size} frames, phase {phase}: handoff {:.2} ms, device wait {:.2} ms, first audible {:.2} ms",
                            ms(handed),
                            ms(read - handed),
                            ms(onset)
                        );
                        assert_eq!(handed, 2 * step);
                        assert!((read..read + step).contains(&onset));
                        assert!(onset <= size + 4 * step);
                    }
                }
            }
            Ok(())
        }

        #[test]
        fn an_immediate_large_read_cannot_conceal_a_future_on_time_packet() -> agentengine_core::Result {
            const COUNT: u16 = 40;
            let mut packet = generated()?;
            for (rate, blocks) in
                [(8000, &[1024usize][..]), (16_000, &[160, 80, 1024, 128]), (48_000, &[480, 1024, 64, 160])]
            {
                let (mut controller, mut mixer) = Mixer::new(rate);
                let mut ear = Output::device();
                ear.rate(rate);
                let _playing = controller.play(Player::default(), ear.source(1))?;
                ear.level(1, 1.);
                let wire = Queue::default();
                let mut listener = Listener::new();
                let mut next = 0i32;
                let mut calls = 0;
                let mut heard = 0;
                for tick in 0..2 * COUNT + 32 {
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
                    if state.decoded == 0 {
                        continue;
                    }
                    // The very first read lands immediately after decode.
                    // Later deadlines advance in hardware frames, including
                    // the fractional worker step left over from the last one.
                    while next <= 0 {
                        let size = blocks[calls % blocks.len()];
                        let mut frames = vec![[0.; 2]; size];
                        mixer.mix(&mut frames);
                        heard += frames.iter().filter(|frame| frame[0].abs() > 1e-4).count();
                        next += size as i32;
                        calls += 1;
                    }
                    next -= (rate / 100) as i32;
                }
                assert_eq!(listener.state()[1].decoded, u64::from(COUNT));
                assert!(heard > (rate / 2) as usize, "{rate}: {heard}");
                assert_eq!(ear.queued(1), 0);
            }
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
        fn a_final_packet_lights_the_meter_only_after_device_silence() -> agentengine_core::Result {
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
                if frames.iter().any(|frame| frame[0].abs() > 0.001) {
                    assert!(peak > 0. && peak <= 0.5);
                    assert_eq!(listener.state()[1].level, 0.);
                    audible += 1;
                } else if audible == 0 {
                    assert_eq!(peak, 0.);
                }
            }
            assert!(audible >= 2);
            assert_eq!(ear.audible(1), 0.);
            for reset in [false, true] {
                ear.push(1, &[0.5; FRAME]);
                assert!(ear.queued(1) > ear.waiting(1));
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
        assert_eq!(out.queued(1), RESERVE);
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
            assert_eq!(out.queued(1), read + FRAME / 2);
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
        let mut read = [[0.; 2]; FRAME];
        mixer.mix(&mut read);
        assert!(read.iter().all(|s| s[0] <= 0.) && read[FRAME - 1][0] < -0.25);
        Ok(())
    }
}
