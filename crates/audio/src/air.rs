//! What lies between a sound and the ear. It is set for each play, while it runs, without a command.
use crate::{LowPass, ROOMS, dsp::Coeff, dsp::db_to_linear};
use agentengine_core::Vec3;
use std::sync::atomic::{AtomicU64, Ordering, fence};

/// The way of a sound to the ear, and which places answer it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Air {
    /// Fraction of the original loudness, 0 to 1.
    pub gain: f32,
    /// Low pass cutoff in Hz. Infinity leaves every sample unchanged.
    pub cutoff_hz: f32,
    /// How much of the sound each room gets, 0 to 1. See [`Controller::room`](crate::Controller::room).
    pub rooms: [f32; ROOMS],
    /// Pitch multiplier, 0.5 to 2. Changes glide over 1024 output frames.
    pub pitch: f32,
    /// Where the sound seems to come from. Without it the player's own position counts.
    pub from: Option<Vec3>,
}

impl Default for Air {
    fn default() -> Self {
        Self { gain: 1., cutoff_hz: f32::INFINITY, rooms: [0.; ROOMS], pitch: 1., from: None }
    }
}

/// The original mixer packed the wall and the room sends in 16 bits each.
fn part(value: f32) -> f32 {
    const PARTS: f32 = u16::MAX as f32;
    (value.clamp(0., 1.) * PARTS).round() / PARTS
}

impl Air {
    /// 0 means nothing in between. A thick wall at 1 takes 14 dB and nearly all above 450 Hz.
    pub fn behind(wall: f32) -> Self {
        let wall = part(wall);
        if wall == 0. {
            return Self::default();
        }
        Self { gain: db_to_linear(-14. * wall), cutoff_hz: 16000. * (450f32 / 16000.).powf(wall), ..Self::default() }
    }

    pub(crate) fn good(&self) -> bool {
        (0. ..=1.).contains(&self.gain)
            && self.cutoff_hz > 0.
            && self.rooms.iter().all(|part| (0. ..=1.).contains(part))
            && (0.5..=2.).contains(&self.pitch)
            && self.from.is_none_or(|from| from.is_finite())
    }

    /// Keep the room sends of existing scenes bit for bit, including on the first block.
    pub(crate) fn for_mixer(self) -> Self {
        Self { rooms: self.rooms.map(part), ..self }
    }

    pub(crate) fn filter(&self, rate: u32) -> Coeff {
        if self.cutoff_hz == f32::INFINITY {
            return Coeff::SAME;
        }
        Coeff::low(rate, LowPass { cutoff_hz: self.cutoff_hz, ..LowPass::default() })
    }

    fn pack(self) -> [u64; 5] {
        let pair = |a: f32, b: f32| u64::from(a.to_bits()) | u64::from(b.to_bits()) << 32;
        let from = self.from.unwrap_or(Vec3::ZERO);
        [
            pair(self.gain, self.cutoff_hz),
            pair(self.rooms[0], self.rooms[1]),
            pair(self.pitch, from.x),
            pair(from.y, from.z),
            u64::from(self.from.is_some()),
        ]
    }

    fn unpack([volume, rooms, pitch, place, moved]: [u64; 5]) -> Self {
        let low = |word| f32::from_bits(word as u32);
        let high = |word: u64| f32::from_bits((word >> 32) as u32);
        Self {
            gain: low(volume),
            cutoff_hz: high(volume),
            rooms: [low(rooms), high(rooms)],
            pitch: low(pitch),
            from: (moved != 0).then(|| Vec3::new(high(pitch), low(place), high(place))),
        }
    }
}

/// One publication at a time, even when two copies of a playback set the air.
/// The callback never waits. An interrupted read leaves the last complete value in place.
pub(crate) struct Shared {
    version: AtomicU64,
    words: [AtomicU64; 5],
}

impl Shared {
    pub fn new(air: Air) -> Self {
        Self { version: AtomicU64::new(0), words: air.pack().map(AtomicU64::new) }
    }

    pub fn store(&self, air: Air) {
        let words = air.pack();
        let version = loop {
            let version = self.version.load(Ordering::Relaxed);
            if version & 1 == 0
                && self
                    .version
                    .compare_exchange_weak(version, version.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
            {
                break version;
            }
            std::hint::spin_loop();
        };
        // No word of the new value can be published before the odd count.
        fence(Ordering::Release);
        for (word, bits) in self.words.iter().zip(words) {
            word.store(bits, Ordering::Relaxed);
        }
        self.version.store(version.wrapping_add(2), Ordering::Release);
    }

    pub fn changed(&self, last: &mut u64) -> Option<Air> {
        let version = self.version.load(Ordering::Acquire);
        if version == *last || version & 1 != 0 {
            return None;
        }
        let words = self.words.each_ref().map(|word| word.load(Ordering::Relaxed));
        // Complete the read of all words before checking the count a second time.
        fence(Ordering::Acquire);
        if self.version.load(Ordering::Relaxed) != version {
            return None;
        }
        *last = version;
        Some(Air::unpack(words))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_wall_curve_and_room_sends_keep_their_rounding() {
        for wall in [0., 0.000001, 0.00001, 0.125, 0.5, 0.87, 1.] {
            let old = |value: f32| (value * 65535.).round() as u16 as f32 / 65535.;
            let air = Air { rooms: [wall, 1. - wall], ..Air::behind(wall) }.for_mixer();
            assert_eq!(air.rooms, [old(wall), old(1. - wall)]);
            assert_eq!(air.gain, db_to_linear(-14. * old(wall)));
            let cutoff = 16000. * (450f32 / 16000.).powf(old(wall));
            let filter = if old(wall) == 0. {
                Coeff::SAME
            } else {
                Coeff::low(48000, LowPass { cutoff_hz: cutoff, ..LowPass::default() })
            };
            assert!(air.filter(48000) == filter);
        }
    }

    #[test]
    fn the_callback_never_waits_for_an_unfinished_change() {
        let shared = Shared::new(Air::default());
        let mut version = 0;
        shared.version.store(1, Ordering::Relaxed);
        shared.words[0].store(0, Ordering::Relaxed);
        assert_eq!(shared.changed(&mut version), None);
        assert_eq!(version, 0);
    }

    #[test]
    fn concurrent_writers_publish_whole_values() {
        let choices = [
            Air { gain: 0.1, cutoff_hz: 123., rooms: [0.2, 1.], pitch: 1.5, from: Some(Vec3::new(-3., 0., 5.)) },
            Air { gain: 0.8, cutoff_hz: 432., rooms: [1., 0.6], pitch: 0.5, from: None },
        ];
        let shared = Shared::new(Air::default());
        let mut version = 0;
        std::thread::scope(|scope| {
            for choice in &choices {
                scope.spawn(|| {
                    for _ in 0..500_000 {
                        shared.store(*choice);
                    }
                });
            }
            for _ in 0..1_000_000 {
                if let Some(air) = shared.changed(&mut version) {
                    assert!(choices.contains(&air));
                }
            }
        });
        if let Some(air) = shared.changed(&mut version) {
            assert!(choices.contains(&air));
        }
        assert_eq!(version, 2_000_000);
    }
}
