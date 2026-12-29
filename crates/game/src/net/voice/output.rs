//! Only the game thread and the voice worker share the writing ends. The
//! audio callback sees only the lock-free reading end of each live stream.
use super::PLAYERS;
use agentengine_audio::{LiveIn, Reverb, Source, live_room};
use agentengine_voice::{Ear, FRAME, RATE};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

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
    #[cfg(not(feature = "packaged"))]
    direct: bool,
    #[cfg(not(feature = "packaged"))]
    via: [Option<agentengine_world::Entity>; 4],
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
                channel.input.clear();
            }
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.channels, &other.channels)
    }

    pub fn source(&self, slot: usize) -> Source {
        let seconds = if self.read_bound(slot as u8) == FRAME / 2 { 0.1 } else { 0.16 };
        let (input, source) = live_room(RATE, seconds);
        self.remove(slot);
        self.channels.lock().unwrap()[slot] = Some(Channel {
            input,
            gain: 0.,
            #[cfg(not(feature = "packaged"))]
            direct: false,
            #[cfg(not(feature = "packaged"))]
            via: [None; 4],
        });
        source
    }

    pub fn gain(&self, slot: usize) -> f32 {
        let channels = self.channels.lock().unwrap();
        channels[slot].as_ref().filter(|c| c.input.connected()).map_or(0., |c| c.gain)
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
    fn waiting(&self, speaker: u8) -> usize {
        self.channels
            .lock()
            .unwrap()
            .get(usize::from(speaker))
            .and_then(Option::as_ref)
            .map_or(0, |c| c.input.waiting())
    }

    fn read_bound(&self, _: u8) -> usize {
        self.bound.load(Ordering::Relaxed)
    }

    fn clear(&mut self, speaker: u8) {
        if let Some(Some(channel)) = self.channels.lock().unwrap().get_mut(usize::from(speaker)) {
            channel.input.clear();
        }
    }

    fn push(&mut self, speaker: u8, mono: &[f32]) {
        let mut channels = self.channels.lock().unwrap();
        let Some(Some(channel)) = channels.get_mut(usize::from(speaker)) else { return };
        let input = &mut channel.input;
        // A cold decoder has just one packet ready. The first output interrupt
        // can fall immediately, taking more than that before the next step.
        let prime = &PRIME[..self.read_bound(speaker).saturating_sub(FRAME)];
        if input.waiting() == 0 {
            input.push(prime);
        }
        if input.push(mono) < mono.len() {
            input.clear();
            input.push(prime);
            if input.push(mono) < mono.len() {
                // Multiple rapid clears can fill the reserve until the next
                // callback. Never let a partial stale frame escape.
                input.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_audio::{Mixer, Player};

    #[test]
    fn a_cold_stream_covers_an_immediate_large_read_and_mute_clears_the_remainder() -> agentengine_core::Result {
        let (mut controller, mut mixer) = Mixer::new(RATE);
        let mut out = Output::new(RESERVE);
        let _playing = controller.play(Player::default(), out.source(1))?;
        out.push(1, &[0.5; FRAME]);
        assert_eq!(out.waiting(1), RESERVE);
        let mut first = [[0.; 2]; 1024];
        mixer.mix(&mut first);
        assert!(first[..RESERVE - FRAME].iter().all(|s| *s == [0.; 2]));
        assert!(first[1023][0] > 0.25);
        assert_eq!(out.waiting(1), FRAME / 2);
        out.push(1, &[0.5; FRAME]);
        mixer.mix(&mut first);
        assert!(first.iter().all(|s| s[0] > 0.25));
        out.clear(1);
        assert_eq!(out.waiting(1), 0);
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
            assert_eq!(out.read_bound(1), read + FRAME / 2);
            out.push(1, &[0.5; FRAME]);
            assert_eq!(out.waiting(1), read + FRAME / 2);
            let mut first = [[0.; 2]; 1024];
            mixer.mix(&mut first);
            assert!(first[1023][0] > 0.1);
            assert!(out.waiting(1).abs_diff(FRAME / 2) <= 6);
            out.rate(RATE);
            assert_eq!(out.waiting(1), 0);
            assert_eq!(out.read_bound(1), RESERVE);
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
