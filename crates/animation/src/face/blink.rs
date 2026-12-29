//! A blink belongs to one interval. Its start can be found directly, even after loading a late tick.
use agentengine_core::Tick;
use agentengine_world::{Entity, Random};

const CLOSED: u64 = 8;

pub(super) fn closed(entity: Entity, tick: u64, rate: f32) -> bool {
    if rate <= 0. || !rate.is_finite() {
        return false;
    }
    let interval = ((4 * Tick::RATE) as f32 / rate).round() as u64;
    let interval = interval.max(2 * CLOSED);
    let number = tick / interval;
    let mut random = Random::new(entity.to_bits() ^ number.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let margin = interval / 4;
    let start = margin + random.bits() % (interval - 2 * margin - CLOSED + 1);
    (start..start + CLOSED).contains(&(tick % interval))
}

#[test]
fn every_blink_lasts_eight_ticks_even_when_skipping_ahead() {
    let blinks =
        |entity: u64, rate| (0..960).filter(|&tick| closed(Entity::from_bits(entity), tick, rate)).collect::<Vec<_>>();
    let a = blinks(7, 1.);
    assert_eq!(a.len(), 32);
    for blink in a.chunks_exact(8) {
        assert_eq!(blink[7] - blink[0], 7);
    }
    assert_ne!(a, blinks(8, 1.));
    assert_ne!(a, blinks(7 + (1 << 32), 1.));
    assert_eq!(a, blinks(7, 1.));
    assert_eq!(blinks(7, 2.).len(), 64);
    assert!(blinks(7, 0.).is_empty());
    for rate in [0., 1., f32::MIN_POSITIVE, f32::MAX] {
        let _ = closed(Entity::from_bits(u64::MAX), u64::MAX, rate);
    }
}
