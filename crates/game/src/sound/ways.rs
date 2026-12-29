//! Ways to the ear through marked openings, gaps and the walking mesh.
mod doors;
mod obstacles;
mod paths;

use super::rays::Rays;
use agentengine_audio::Air;
use agentengine_core::{Aabb, Vec3};
use agentengine_world::Entity;
pub use doors::Doors;
#[cfg(feature = "voice")]
pub(super) use paths::Listener;
pub(super) use paths::Paths;
pub use paths::{Shared, Track};

/// At most this many turns on a marked path.
const BENDS: usize = 8;
const LOSS: f32 = 0.6;

/// Visit the gaps along a line at the desired height. Bounds guide rays,
/// never replace them. With many overlapping solids use ordinary probes.
pub(super) fn gaps_between(
    ask: &Rays,
    area: Aabb,
    middle: Vec3,
    half: Vec3,
    across: Vec3,
    mut gap: impl FnMut(f64, f64),
) -> bool {
    let (a, b) = (middle - half, middle + half);
    let along = |p: Vec3| (p - middle).dot(half) / half.length_squared();
    let mut panel = false;
    let mut intervals = [[0.; 2]; 16];
    let mut count = 0;
    ask.walls_in(area, |_, _, bounds| {
        panel = true;
        let slab = Aabb::new(bounds.position - across, bounds.size + across * 2.);
        if let Some(lo) = slab.intersects_segment(a, b)
            && let Some(hi) = slab.intersects_segment(b, a)
        {
            if let Some(interval) = intervals.get_mut(count) {
                *interval = [along(lo).max(-1.), along(hi).min(1.)];
            }
            count += 1;
        }
    });
    if count == 0 || count > intervals.len() {
        return panel;
    }
    intervals[..count].sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    let mut left = -1f64;
    for [start, end] in intervals[..count].iter().copied().chain([[1., 1.]]) {
        if start > left {
            gap(left, start);
        }
        left = left.max(end);
    }
    panel
}

/// Where a sound seems to be and how it got there. Distances in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    /// The apparent world position, as far away as the whole path.
    pub from: Vec3,
    pub length: f32,
    pub detour: f32,
    pub open: f32,
    /// The first four openings, starting at the ear.
    pub via: [Option<Entity>; 4],
    /// Unit directions, both pointing along the path from ear to source.
    pub first: Vec3,
    pub last: Vec3,
    /// Loss in dB at 500 Hz and 4 kHz, after adding the powers.
    pub loss: [f32; 2],
    /// Power at 8 kHz for the apparent direction.
    treble: f32,
    line: [Vec3; BENDS + 2],
    count: u8,
}

impl Route {
    /// Build a path from world points, excluding the two ends from `bends`.
    pub fn through(ear: Vec3, bends: &[Vec3], sound: Vec3, metre: f32, open: f32) -> Option<Self> {
        if bends.len() > BENDS || !(0. < open && open <= 1.) || !metre.is_finite() || metre <= 0. {
            return None;
        }
        let mut line = [Vec3::ZERO; BENDS + 2];
        line[0] = ear;
        line[1..1 + bends.len()].copy_from_slice(bends);
        let count = bends.len() + 2;
        line[count - 1] = sound;
        let legs = line[..count].windows(2).map(|ends| ends[1] - ends[0]);
        let length = legs.clone().map(Vec3::length).sum::<f64>() as f32 / metre;
        if !length.is_finite() || length <= 0. {
            return None;
        }
        let mut nonzero = legs.filter(|leg| leg.length_squared() > 0.);
        let first = nonzero.next()?.normalized();
        let last = nonzero.next_back().map_or(first, Vec3::normalized);
        let detour = (length - ear.distance_to(sound) as f32 / metre).max(0.);
        let from = ear + first * f64::from(length * metre);
        let (loss, treble) = loss(detour, open, LOSS);
        from.is_finite().then_some(Self {
            from,
            length,
            detour,
            open,
            via: [None; 4],
            first,
            last,
            loss,
            treble,
            line,
            count: count as u8,
        })
    }

    /// The actual polyline of the strongest way in world units, including both ends.
    pub fn points(&self) -> &[Vec3] {
        &self.line[..self.count as usize]
    }

    /// A second way carries more energy, never a second copy of the sample.
    fn together(self, other: Self, metre: f32) -> Self {
        let [a, high_a] = self.power();
        let [b, high_b] = other.power();
        let (left, right) = (a + high_a, b + high_b);
        let mut main = if left >= right { self } else { other };
        main.open = (left * self.open + right * other.open) / (left + right);
        main.treble = self.treble + other.treble;
        let bearing = other.treble / main.treble;
        main.mix(self, other, [bearing, right / (left + right)], [a + b, high_a + high_b], metre);
        main
    }

    /// Sound transmitted through the wall keeps the old response. As the opening
    /// closes it takes over the direction and distance as well as both bands.
    fn and_wall(mut self, wall: f32, metre: f32) -> Self {
        let air = Air::behind(wall);
        let through = air.gain * air.gain;
        let high = through / (1. + (4000. / air.cutoff_hz).powi(4));
        let [a, high_a] = self.power();
        let line = self.points();
        let (ear, sound) = (line[0], line[line.len() - 1]);
        let straight = ear.direction_to(sound);
        let direct =
            Self { first: straight, last: straight, length: ear.distance_to(sound) as f32 / metre, detour: 0., ..self };
        // At the ear the wall has already filtered the 500 Hz cue too.
        // Keep its broadband gain for the mixer, which applies that filter.
        let low = through / (1. + (500. / air.cutoff_hz).powi(4));
        // The wall can pass bass while the opening still sets the
        // direction. Limit the wall's pull to under a degree until the
        // opening falls 40 dB below it, then fade back to the wall.
        let treble = through / (1. + (8000. / air.cutoff_hz).powi(4));
        let pull = (treble / (self.treble + treble)).min(1. / 64.);
        let audible = ((a / through - f32::EPSILON) * 10_000.).clamp(0., 1.);
        let bearing = 1. - audible * (1. - pull);
        let distance = (low + high) / (a + high_a + low + high);
        self.mix(self, direct, [bearing, distance], [a + through, high_a + high], metre);
        self.loss = self.loss.map(|db| db.max(0.));
        self
    }

    fn mix(&mut self, a: Self, b: Self, [bearing, part]: [f32; 2], power: [f32; 2], metre: f32) {
        let lean = |a: Vec3, b: Vec3| {
            let v = a.lerp(b, f64::from(bearing));
            if v.length_squared() < 1e-10 { a } else { v.normalized() }
        };
        self.first = lean(a.first, b.first);
        self.last = lean(a.last, b.last);
        self.length = a.length + (b.length - a.length) * part;
        self.detour = a.detour + (b.detour - a.detour) * part;
        self.from = self.line[0] + self.first * f64::from(self.length * metre);
        self.loss = power.map(|p| -10. * p.log10());
    }

    fn power(&self) -> [f32; 2] {
        self.loss.map(|db| 10f32.powf(-db / 10.))
    }

    fn air(&self) -> Air {
        let [low, high] = self.power();
        let excess = (low / high - 1.).max(0.);
        Air {
            gain: low.min(1.).sqrt(),
            cutoff_hz: 4000. / excess.sqrt().sqrt(),
            from: Some(self.from),
            ..Air::default()
        }
    }
}

fn loss(detour: f32, open: f32, factor: f32) -> ([f32; 2], f32) {
    let opening = -10. * open.log10();
    let [low, high, treble] = [500., 4000., 8000.].map(|hz| {
        let n = 2. * detour * hz / 343.;
        (10. * (1. + 20. * n).log10()).min(25.) * factor + opening
    });
    ([low, high], 10f32.powf(-treble / 10.))
}

/// Find the way around a known obstruction, within the remaining ray allowance.
pub trait Finder {
    fn routes(&mut self, ask: &Rays, ear: Vec3, sound: Vec3, range: f32) -> Option<Route>;
}

#[cfg(test)]
mod tests;
