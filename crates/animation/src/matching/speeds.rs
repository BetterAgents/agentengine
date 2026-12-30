//! How fast the recorded steps go. Where the game moves the figure, each is played as fast as the wish.
use super::search::{HZ, LARGE, SMALL};
use super::{Motions, Wish};
use agentengine_core::{Vec3, math::real};
use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

/// Beyond these limits a figure looks asleep or hasty, and a longer or shorter stride is the lesser evil.
const HASTE: [f64; 2] = [0.5, 2.];
/// Metres per second. Who goes no faster stands or only turns, and is played as recorded.
const STANDS: f64 = 0.2;
/// How much quicker rows are played, in four ranges that each have their own bounds.
const RANGES: [f64; 5] = [HASTE[0], FRAC_1_SQRT_2, 1., SQRT_2, HASTE[1]];

/// What a step is for: the wish, and the speeds of the recorded steps where the game moves the figure. `None` where
/// they play as recorded.
#[derive(Clone, Copy)]
pub(super) struct Aim<'a> {
    pub wish: &'a Wish,
    pub speeds: Option<&'a Speeds>,
}

impl<'a> Aim<'a> {
    /// The speed that steps are made to have by playing them quicker or slower, if they are. Who only turns plays them
    /// as recorded. Of a path the quickest third counts, as of a recording: around a corner and up to its end the body
    /// goes as fast as before, and only the straight way gets short.
    pub fn speed(&self) -> Option<(f64, &'a Speeds)> {
        let path = self.wish.path.map_or(0., |[a, b, c]| quickest([Vec3::ZERO, a.0, b.0, c.0]));
        let speed = path.max(real::hypot(self.wish.speed.x(), self.wish.speed.z()));
        self.speeds.filter(|_| speed >= 0.05).map(|speeds| (speed, speeds))
    }

    /// How much quicker the step from this row is played to go as fast as the wish. The search compares it so too.
    pub fn haste(&self, row: usize) -> f64 {
        self.speed().map_or(1., |(speed, speeds)| speeds.haste(row, speed))
    }

    pub fn price(&self, row: usize) -> i64 {
        self.speed().map_or(0, |(speed, speeds)| speeds.price(row, speed))
    }
}

/// How much quicker a step of its `own` speed is played.
fn haste(speed: f64, own: f64) -> f64 {
    if own < STANDS { 1. } else { (speed / own).clamp(HASTE[0], HASTE[1]) }
}

/// What it costs to play a step quicker or slower than recorded: half a squared spread at twice or half its speed. Near
/// its own speed it is almost free, and far from it nothing else counts. Without it a walk in a hurry is as good as a
/// run, a run in slow motion as good as a walk, and going and stopping in turns as good as going slowly.
fn price(speed: f64, own: f64) -> i64 {
    let times = speed.max(STANDS) / own.max(STANDS);
    let off = (times - 1. / times) / 1.5;
    let square = off * off;
    // No wish is so fast that the sum of all costs overflows.
    (0.5 * 4096. * 4096. * square * square).min(1e15).round() as i64
}

/// Made once for a set, as only a figure that the game moves needs it.
#[derive(Debug)]
pub(super) struct Speeds {
    /// Of the step from each row, in metres per second.
    rows: Vec<f32>,
    /// No speed at all, in the units of the lanes 6 to 14.
    pub zeros: [f64; 9],
    pub small: Vec<Span>,
    pub large: Vec<Span>,
}

/// Between which limits the rows of a box are.
#[derive(Clone, Debug)]
pub(super) struct Span {
    own: [f32; 2],
    /// Where they are after a second, in the lanes 19 and 20, for each of the `RANGES`.
    ends: [[[i16; 2]; 2]; 4],
}

impl Speeds {
    pub fn of(set: &Motions) -> Self {
        let rows: Vec<_> = (0..set.frames.len()).map(|i| own(set, i)).collect();
        let spans: Vec<_> = rows.iter().enumerate().map(|(i, &own)| Span::of(set, i, own)).collect();
        let join = |part: &[Span]| part[1..].iter().fold(part[0].clone(), Span::join);
        let boxes = |count: usize| -> Vec<Span> { spans.chunks(count).map(join).collect() };
        Self { small: boxes(SMALL), large: boxes(LARGE), zeros: std::array::from_fn(|k| set.zero(6 + k)), rows }
    }

    pub fn haste(&self, row: usize, speed: f64) -> f64 {
        haste(speed, self.rows[row].into())
    }

    pub fn price(&self, row: usize, speed: f64) -> i64 {
        price(speed, self.rows[row].into())
    }
}

/// The speed of the quickest third of the second after a row. With the mean of the second a run that comes to a stop, or
/// a start from a stand, would count as a walk, and its legs would run in a hurry.
fn own(set: &Motions, i: usize) -> f32 {
    quickest([0., 10., 20., 30.].map(|rows| set.later(i, rows).0)) as f32
}

/// The speed of the quickest third of a second, between four places over the ground.
fn quickest(at: [Vec3; 4]) -> f64 {
    let third = |k: usize| real::hypot((at[k + 1].x - at[k].x).into(), (at[k + 1].z - at[k].z).into());
    // To the millimetre. Else noise in the places hurries a step a little that goes just as fast as the wish.
    (3000. * third(0).max(third(1)).max(third(2))).round() / 1000.
}

impl Span {
    fn of(set: &Motions, i: usize, own: f32) -> Self {
        let turned = real::sincosf(-set.frames[i].yaw);
        let ends = std::array::from_fn(|range| {
            // Between two rows the way is straight, so it is farthest at one of them or at an end of the range.
            let [from, to] = [RANGES[range], RANGES[range + 1]].map(|haste| haste * HZ);
            let between = (from.ceil() as usize..=to as usize).map(|rows| rows as f64);
            let ways = between.chain([from, to]).map(|rows| {
                let [x, z] = set.offset(i, set.later(i, rows).0, turned);
                [set.lane(19, x), set.lane(20, z)]
            });
            ways.fold([[i16::MAX, i16::MIN]; 2], |[x, z], [a, b]| {
                [[x[0].min(a), x[1].max(a)], [z[0].min(b), z[1].max(b)]]
            })
        });
        Self { own: [own; 2], ends }
    }

    fn join(mut self, other: &Self) -> Self {
        self.own = [self.own[0].min(other.own[0]), self.own[1].max(other.own[1])];
        for (a, b) in self.ends.iter_mut().flatten().zip(other.ends.iter().flatten()) {
            *a = [a[0].min(b[0]), a[1].max(b[1])];
        }
        self
    }

    /// Between which limits the haste of its rows is.
    pub fn haste(&self, speed: f64) -> [f64; 2] {
        let [slow, quick] = self.own.map(f64::from);
        // The slowest are hurried most, but those that stand play as recorded.
        let [low, high] = [haste(speed, quick), haste(speed, slow.max(STANDS))];
        if slow >= STANDS {
            [low, high]
        } else if quick < STANDS {
            [1., 1.]
        } else {
            [low.min(1.), high.max(1.)]
        }
    }

    /// What the haste of its cheapest row costs at least.
    pub fn price(&self, speed: f64) -> i64 {
        let [slow, quick] = self.own.map(f64::from);
        price(speed, speed.max(slow).min(quick))
    }

    /// Between which limits the lanes 19 and 20 of its rows are, if they are played with a haste between these.
    pub fn ends(&self, [low, high]: [f64; 2]) -> [[i64; 2]; 2] {
        let mut ends = [[i64::MAX, i64::MIN]; 2];
        for (range, lanes) in self.ends.iter().enumerate() {
            if low <= RANGES[range + 1] && RANGES[range] <= high {
                for (end, &[from, to]) in ends.iter_mut().zip(lanes) {
                    // One more on both sides makes up for rounding between two rows.
                    *end = [end[0].min(i64::from(from) - 1), end[1].max(i64::from(to) + 1)];
                }
            }
        }
        ends
    }
}

#[test]
fn a_step_near_its_own_speed_is_almost_free_and_costs_the_same_at_every_speed() {
    let spreads = |speed, own| price(speed, own) as f64 / (4096. * 4096.);
    for own in [0.4, 1., 1.2, 3.] {
        assert!(spreads(1.1 * own, own) < 0.001 && spreads(own / 1.1, own) < 0.001);
        assert!((spreads(2. * own, own) - 0.5).abs() < 1e-6 && (spreads(own / 2., own) - 0.5).abs() < 1e-6);
        assert!(spreads(4. * own, own) > 15.);
    }
    // A stand is no slow walk.
    assert!(spreads(0.5, 0.) > 1. && spreads(0.5, 0.9) < 0.3);
    assert!(price(f64::INFINITY, 0.) <= 1_000_000_000_000_000);
}
