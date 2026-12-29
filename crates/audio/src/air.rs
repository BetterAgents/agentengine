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

/// The three parameters of a spatial player that can change with camera scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Falloff {
    pub unit_size: f32,
    pub max_distance: f32,
    pub max_db: f32,
}

// A unit size is positive. Its sign bit is free, and zero means that
// the player's own falloff still applies.
const MOVED: u64 = 1 << 31;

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

    fn pack(self, falloff: Option<Falloff>) -> [u64; 5] {
        let pair = |a: f32, b: f32| u64::from(a.to_bits()) | u64::from(b.to_bits()) << 32;
        let from = self.from.unwrap_or(Vec3::ZERO);
        let mut flags = if self.from.is_some() { MOVED } else { 0 };
        let rooms = if let Some(falloff) = falloff {
            flags |= pair(falloff.unit_size, falloff.max_distance);
            // for_mixer has already rounded both sends to 16-bit levels.
            let [a, b] = self.rooms.map(|level| (level * 65535.).round() as u64);
            a | b << 16 | u64::from(falloff.max_db.to_bits()) << 32
        } else {
            pair(self.rooms[0], self.rooms[1])
        };
        [pair(self.gain, self.cutoff_hz), rooms, pair(self.pitch, from.x), pair(from.y, from.z), flags]
    }

    fn unpack([volume, rooms, pitch, place, flags]: [u64; 5]) -> (Self, Option<Falloff>) {
        let low = |word| f32::from_bits(word as u32);
        let high = |word: u64| f32::from_bits((word >> 32) as u32);
        let (rooms, falloff) = if flags & !MOVED != 0 {
            let falloff = Falloff { unit_size: low(flags & !MOVED), max_distance: high(flags), max_db: high(rooms) };
            ([rooms as u16, (rooms >> 16) as u16].map(|n| f32::from(n) / 65535.), Some(falloff))
        } else {
            ([low(rooms), high(rooms)], None)
        };
        let air = Self {
            gain: low(volume),
            cutoff_hz: high(volume),
            rooms,
            pitch: low(pitch),
            from: (flags & MOVED != 0).then(|| Vec3::new(high(pitch), low(place), high(place))),
        };
        (air, falloff)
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
        Self { version: AtomicU64::new(0), words: air.pack(None).map(AtomicU64::new) }
    }

    pub fn store(&self, air: Air, falloff: Option<Falloff>) {
        let words = air.pack(falloff);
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

    pub fn changed(&self, last: &mut u64) -> Option<(Air, Option<Falloff>)> {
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
    fn a_falloff_override_preserves_every_rounded_room_level() {
        let falloff = Falloff { unit_size: 4.2, max_distance: 9.75, max_db: -8.5 };
        for level in 0..=u16::MAX {
            let rooms = [level, u16::MAX - level].map(|n| f32::from(n) / 65535.);
            let from = level.is_multiple_of(2).then_some(Vec3::new(-1., 2., -3.));
            let air = Air { rooms, from, ..Air::default() }.for_mixer();
            let (restored, distance) = Air::unpack(air.pack(Some(falloff)));
            assert_eq!(restored.rooms.map(f32::to_bits), air.rooms.map(f32::to_bits));
            assert_eq!((restored, distance), (air, Some(falloff)));
            assert_eq!(Air::unpack(air.pack(None)), (air, None));
        }
    }

    #[test]
    fn a_change_of_range_affects_only_one_play_of_a_shared_id() {
        use crate::{Clip, Mixer, Player, Spatial};
        let (mut controller, mut mixer) = Mixer::new(48000);
        let clip = Clip::generated(48000, vec![[0.1; 2]; 24000]).unwrap();
        let player = |position| Player {
            spatial: Some(Spatial { position, filter_db: 0., ..Spatial::default() }),
            polyphony: 2,
            ..Player::default()
        };
        let left = controller.play(player(Vec3::LEFT), clip.clone()).unwrap();
        let right = controller.play(player(Vec3::RIGHT), clip).unwrap();
        let mut block = [[0.; 2]; 2048];
        mixer.mix(&mut block);
        let both = block[2047];
        assert!((both[0] - both[1]).abs() < 1e-6 && both[0] > 0.01);
        let close = Spatial { max_distance: 0.5, ..Spatial::default() };
        left.set_air_with_falloff(Air::default(), close);
        // Invalid controls must leave the entire last publication intact.
        for invalid in [
            Spatial { unit_size: 0., ..close },
            Spatial { unit_size: -1., ..close },
            Spatial { max_distance: f32::INFINITY, ..close },
            Spatial { max_db: f32::NAN, ..close },
        ] {
            left.set_air_with_falloff(Air { pitch: 2., ..Air::default() }, invalid);
        }
        crate::allocation::no_heap(|| mixer.mix(&mut block));
        let [l, r] = block[2047];
        assert!(r > l * 1.5 && l > 0.01, "{l} {r}");
        right.set_air_with_falloff(Air::default(), close);
        crate::allocation::no_heap(|| mixer.mix(&mut block));
        assert_eq!(block[2047], [0.; 2]);
        left.set_air(Air::default());
        right.set_air(Air::default());
        mixer.mix(&mut block);
        // The two shelves retain their own single-precision history.
        for (heard, before) in block[2047].into_iter().zip(both) {
            assert!((heard - before).abs() < 1e-6);
        }
        assert_eq!(left.position(), Some(8192. / 48000.));
        assert_eq!(left.position(), right.position());
    }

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
            (
                Air { gain: 0.1, cutoff_hz: 123., rooms: [0.2, 1.], pitch: 1.5, from: Some(Vec3::new(-3., 0., 5.)) },
                Some(Falloff { unit_size: 1., max_distance: 3., max_db: -6. }),
            ),
            (Air { gain: 0.8, cutoff_hz: 432., rooms: [1., 0.6], pitch: 0.5, from: None }, None),
        ];
        let shared = Shared::new(Air::default());
        let mut version = 0;
        std::thread::scope(|scope| {
            for choice in &choices {
                scope.spawn(|| {
                    for _ in 0..500_000 {
                        shared.store(choice.0, choice.1);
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
