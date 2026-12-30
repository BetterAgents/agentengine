//! The feet and hips are taken as they are. The path and heading are those the figure wants.
use super::{Frame, Motions, Wish};
use crate::space::{self, By};
use agentengine_core::math::real;
use agentengine_core::{Quat, Tick, Vec3};
use std::f64::consts::{PI, TAU};

// Treat the same millimetre of recorded sway as quiet on selection,
// continuation and restart. Displacements include yaw at a metre's reach.
pub(super) const SWAY_SQUARED: f32 = 0.001 * 0.001;
const UNIT: f32 = 4096.0;
const SMALL: usize = 16;
const LARGE: usize = 64;
pub(super) const EVERY: u64 = 6;
pub(super) const ROWS: usize = (EVERY * 30).div_ceil(Tick::RATE as u64) as usize;

// Squared displacement, including the turn at a metre's reach.
fn displacement(a: &Frame, b: &Frame) -> f32 {
    let d = b.root - a.root;
    let turn = b.yaw - a.yaw;
    d.x * d.x + d.z * d.z + turn * turn
}

// Remaining fraction of a critically damped change starting at rest, and its time integral.
// (1 + x) exp(-x) = 1/2 at x = 1.67835, so both speed and heading halve their error at 0.2 s.
fn spring(t: f64) -> (f64, f64) {
    const RATE: f64 = 1.678_346_990_016_660_5 / 0.2;
    let e = real::exp(-RATE * t);
    ((1. + RATE * t) * e, (2. / RATE) * (1. - e) - t * e)
}

impl Wish {
    /// Below 5 cm/s and a tenth of a radian a figure rests. A game that works the wish out from
    /// where the figure is and faces almost never asks for exactly nothing.
    pub(super) fn stops(&self) -> bool {
        let still = |at: Vec3, turn: f64, seconds: f64| {
            let turn = (turn + PI).rem_euclid(TAU) - PI;
            Vec3::new(at.x, 0., at.z).length() < 0.05 * seconds && turn.abs() < 0.1
        };
        match &self.path {
            Some(path) => path.iter().zip([1. / 3., 2. / 3., 1.]).all(|(&(at, turn), t)| still(at, turn, t)),
            None => still(self.speed, self.heading, 1.),
        }
    }

    /// Nothing at all, once the wish is so small. Its last trace must not count as a new wish.
    pub(super) fn settle(&mut self) {
        if self.stops() {
            *self = Self { path: self.path.map(|_| [(Vec3::ZERO, 0.); 3]), ..Self::default() };
        }
    }

    /// Offsets and headings at 1/3, 2/3 and 1 second, starting now, without the search lead.
    pub fn trajectory(&self, velocity: Vec3) -> [(Vec3, f64); 3] {
        self.ahead(velocity, 0.)
    }

    /// The path used by [`Motions::query`]. A prediction anticipates the next search in six ticks.
    /// Its offsets start there. Explicit waypoints always keep their own times and headings.
    pub fn search_trajectory(&self, velocity: Vec3) -> [(Vec3, f64); 3] {
        self.ahead(velocity, EVERY as f64 * Tick::DT)
    }

    // Where the wish leads in a second from rest, as `Motions::second`.
    fn second(&self) -> Vec3 {
        let path = self.search_trajectory(Vec3::ZERO);
        // Unwrap successive waypoints so a turn past pi keeps its direction.
        let heading = path.iter().fold(0., |angle, (_, yaw)| angle + (yaw - angle + PI).rem_euclid(TAU) - PI);
        Vec3::new(path[2].0.x, heading as f32, path[2].0.z)
    }

    fn ahead(&self, velocity: Vec3, lead: f64) -> [(Vec3, f64); 3] {
        if let Some(path) = self.path {
            return path;
        }
        let start = spring(lead).1;
        let angle = (self.heading + PI).rem_euclid(TAU) - PI;
        [1.0 / 3.0, 2.0 / 3.0, 1.0].map(|t| {
            let (left, carry) = spring(lead + t);
            let place = self.speed * t + (velocity - self.speed) * (carry - start);
            (place, angle * (1. - left))
        })
    }
}

// How far apart two seconds end. Without a path the wish says where to face and not which way round.
fn miss(row: Vec3, wanted: Vec3, path: bool) -> f64 {
    let mut turn = f64::from(row.y - wanted.y);
    if !path {
        turn = (turn + PI).rem_euclid(TAU) - PI;
    }
    Vec3::new(row.x - wanted.x, turn as f32, row.z - wanted.z).length()
}

impl Motions {
    /// The smoothed ground velocity at a row, expressed in that frame's horizontal space.
    pub fn velocity(&self, row: u32) -> Vec3 {
        let i = row as usize;
        let Some(frame) = self.frames.get(i) else { return Vec3::ZERO };
        let distance = if let Some(next) = self.frames.get(i + 1).filter(|next| next.clip == frame.clip) {
            next.root - frame.root
        } else if let Some(last) = self.frames.get(i.saturating_sub(1)).filter(|last| last.clip == frame.clip) {
            frame.root - last.root
        } else {
            Vec3::ZERO
        };
        space::turn(Quat::from_axis_angle(Vec3::UP, -f64::from(frame.yaw)), distance.by(30.0))
    }

    /// A search row in the units of this set. Without a current frame, start from the mean pose at rest.
    pub fn query(&self, current: Option<u32>, wish: &Wish) -> [i16; 32] {
        let mut row = [0; 32];
        if let Some(now) = current.and_then(|i| self.features.get(i as usize)) {
            row[..15].copy_from_slice(&now[..15]);
        }
        let path = wish.search_trajectory(current.map_or(Vec3::ZERO, |i| self.velocity(i)));
        for (k, (offset, heading)) in path.into_iter().enumerate() {
            let (s, c) = real::sincosf(heading as f32);
            for (at, x) in [(15, offset.x), (16, offset.z), (21, -s), (22, -c)] {
                let lane = at + 2 * k;
                let [mean, scale] = self.scale[lane];
                row[lane] = (UNIT * (x - mean) / scale).round() as i16;
            }
        }
        row
    }

    /// The best eligible row. With a current row, `feel` discounts its cost by up to one squared spread.
    /// Ties go to the lower row, including ties with the discounted cost.
    pub fn search(&self, query: &[i16; 32], current: Option<u32>) -> Option<u32> {
        self.nearest(query, current, None, |_| true)
    }

    /// On a stop, prefer a recorded pause or a stride that slows down. Leave
    /// room to search again before the tail unless that tail is at rest.
    pub(super) fn choose(&self, query: &[i16; 32], current: Option<u32>, stop: bool) -> Option<u32> {
        #[cfg(test)]
        SEARCHES.set(SEARCHES.get() + 1);
        let best = self.search(query, current)?;
        if stop && (!self.can_stop(best as usize) || !self.slows(best as usize)) {
            // Room for another search is useful only if the replacement brings
            // the path at least as close to rest. Ignore the current pose and momentum.
            let limit = self.drift(best as usize);
            let fits = |i| self.can_stop(i) && self.drift(i) <= limit;
            // Where the second ends is a part of the drift.
            let within = |limit: f32| Some((Vec3::ZERO, f64::from(limit).sqrt()));
            if let Some(brake) = self.nearest(query, current, within(limit), |i| self.slows(i) && fits(i)) {
                return Some(brake);
            }
            // Even an idle too short to search again beats going on, also while the best
            // row still has room. Take what covers less than half the ground of that row.
            if let Some(calmer) = self.nearest(query, current, within(0.25 * limit), |i| self.drift(i) < 0.25 * limit) {
                return Some(calmer);
            }
            if !self.can_stop(best as usize) {
                return self.nearest(query, current, within(limit), fits).or(Some(best));
            }
        }
        Some(best)
    }

    /// As [`Self::choose`]. From a stand each step costs more in the feet and hips than a slow path
    /// can win back. If the best row all but ignores a wish that moves, take one that answers it.
    pub(super) fn answer(&self, query: &[i16; 32], current: Option<u32>, wish: &Wish) -> Option<u32> {
        let stop = wish.stops();
        let best = self.choose(query, current, stop)?;
        let (wanted, path) = (wish.second(), wish.path.is_some());
        let (asked, end) = (wanted.length(), self.second(best as usize));
        if !stop && end.length() < 0.25 * asked && miss(end, wanted, path) > 0.75 * asked {
            let near = |i: usize| miss(self.second(i), wanted, path) < 0.5 * asked;
            return self.nearest(query, current, Some((wanted, 0.5 * asked)), near).or(Some(best));
        }
        Some(best)
    }

    // A match for the current foot speed can keep a stride going indefinitely.
    // On a stop, look for a pause until the next search or a recorded brake.
    fn slows(&self, i: usize) -> bool {
        let Some(steps) = self.frames.get(i..=i + 30) else { return false };
        // Compare squared distances. A brake covers less than half as much
        // ground in the last third of the prediction as in the first.
        self.pauses(i) || displacement(&steps[20], &steps[30]) < 0.25 * displacement(&steps[0], &steps[10])
    }

    // Where a row leads in a second, in its own space: to the side, the turn at a metre's reach, back.
    pub(super) fn second(&self, i: usize) -> Vec3 {
        let start = &self.frames[i];
        let end = self.frames[i..].iter().take(31).take_while(|row| row.clip == start.clip).last().unwrap_or(start);
        let step = space::turn(Quat::from_axis_angle(Vec3::UP, -f64::from(start.yaw)), end.root - start.root);
        Vec3::new(step.x, end.yaw - start.yaw, step.z)
    }

    /// The slowest wish in m/s that [`Self::answer`] has a row for, forward, back, left and right.
    pub(super) fn slowest(&self) -> [Option<f32>; 4] {
        let rows = (0..self.frames.len()).filter(|&i| !self.frames[i].last);
        let ends: Vec<_> = rows.map(|i| self.second(i)).collect();
        [Vec3::FORWARD, Vec3::BACK, Vec3::LEFT, Vec3::RIGHT].map(|way| {
            (1..100).map(|tenths| tenths as f32 / 10.).find(|&speed| {
                let wanted = Wish { speed: way.by(speed), ..Wish::default() }.second();
                ends.iter().any(|&end| miss(end, wanted, false) < 0.5 * wanted.length())
            })
        })
    }

    /// Whether `next` ends its second clearly closer to the wish than the `running` step ends its own.
    /// Both count from the row they start at, and the wish counts from rest, so neither the playhead
    /// nor the present speed can change the answer.
    pub(super) fn gains(&self, running: usize, next: usize, wish: &Wish) -> bool {
        let (old, new) = (self.second(running), self.second(next));
        let (wanted, path) = (wish.second(), wish.path.is_some());
        let margin = 0.1 * old.length().max(new.length());
        miss(old, wanted, path) - miss(new, wanted, path) > margin.max(0.01)
    }

    pub(super) fn pauses(&self, i: usize) -> bool {
        self.quiet(i, i, ROWS)
    }

    pub(super) fn quiet(&self, origin: usize, i: usize, rows: usize) -> bool {
        let start = &self.frames[origin];
        self.frames[i..]
            .iter()
            .take(rows.saturating_add(1))
            .take_while(|row| row.clip == start.clip)
            .all(|row| displacement(start, row) <= SWAY_SQUARED)
    }

    // The three predicted displacements and the turn at a metre's reach.
    fn drift(&self, row: usize) -> f32 {
        let start = &self.frames[row];
        let mut sum = 0.;
        for ahead in [10, 20, 30] {
            let Some(end) = self.frames.get(row + ahead).filter(|f| f.clip == start.clip) else {
                return f32::INFINITY;
            };
            sum += displacement(start, end);
        }
        sum
    }

    fn can_stop(&self, i: usize) -> bool {
        self.room_to_search(i) || self.still(i)
    }

    fn room_to_search(&self, i: usize) -> bool {
        self.frames.get(i + ROWS).is_some_and(|later| later.clip == self.frames[i].clip && !later.last)
    }

    // Farthest excursion from this pose, in metres squared with a turn at a metre's
    // reach. Check between the forecast samples too. A step can end where it began.
    pub(super) fn excursion(&self, i: usize) -> f32 {
        let start = &self.frames[i];
        self.frames[i + 1..]
            .iter()
            .take(32)
            .take_while(|row| row.clip == start.clip)
            .map(|row| displacement(start, row))
            .fold(0., f32::max)
    }

    /// A recorded stop can use the remainder of the clip. A turn in place or
    /// a later change of support is not a stop, even when the next row is still.
    pub(super) fn still(&self, i: usize) -> bool {
        let Some((a, tail)) = self.frames.get(i..).and_then(|rows| rows.split_first()) else { return false };
        !a.last
            && tail.first().is_some_and(|next| next.clip == a.clip && next.last)
            && tail
                .iter()
                .take_while(|b| b.clip == a.clip)
                .all(|b| a.root == b.root && a.yaw == b.yaw && a.planted == b.planted)
    }

    /// Whether every row of a box ends its second farther than `reach` from a place on the ground.
    pub(super) fn misses(&self, [low, high]: &[[i16; 32]; 2], (place, reach): (Vec3, f64)) -> bool {
        let off = |lane: usize, x: f64| {
            let [mean, scale] = self.scale[lane].map(f64::from);
            let unit = scale / f64::from(UNIT);
            // A little more on both sides makes up for rounding. What lies beyond the largest number has no limit.
            let more = unit + 0.001;
            let from = if low[lane] > i16::MIN { f64::from(low[lane]) * unit + mean - more } else { f64::MIN };
            let to = if high[lane] < i16::MAX { f64::from(high[lane]) * unit + mean + more } else { f64::MAX };
            x - x.max(from).min(to)
        };
        real::hypot(off(19, place.x()), off(20, place.z())) > reach
    }

    /// The nearest row that `allow` takes. None that it takes may end its second farther from a place than `within`
    /// says, so that the boxes without such a row need no look.
    fn nearest(
        &self,
        query: &[i16; 32],
        current: Option<u32>,
        within: Option<(Vec3, f64)>,
        allow: impl Fn(usize) -> bool,
    ) -> Option<u32> {
        let misses = |lanes| within.is_some_and(|within| self.misses(lanes, within));
        let n = self.frames.len().min(self.features.len());
        let mut best = (i64::MAX, usize::MAX);
        if let Some(i) = current.map(|i| i as usize).filter(|&i| i < n && !self.frames[i].last && allow(i)) {
            let stay = (self.feel.clamp(0., 1.) * UNIT * UNIT).round() as i64;
            best = (distance(query, &self.features[i]) - stay, i);
        }
        // Every row in a box is at least as far as its nearest point. Include the first index in the
        // comparison: the current frame can be later than a tying row in a box we have yet to visit.
        for start in (0..n).step_by(LARGE) {
            if (0, start) >= best {
                break;
            }
            if self.large.get(start / LARGE).is_some_and(|b| (bound(query, b), start) >= best || misses(b)) {
                continue;
            }
            for first in (start..(start + LARGE).min(n)).step_by(SMALL) {
                if self.small.get(first / SMALL).is_some_and(|b| (bound(query, b), first) >= best || misses(b)) {
                    continue;
                }
                #[cfg(test)]
                BOXES.set(BOXES.get() + 1);
                for i in first..(first + SMALL).min(n) {
                    // Ask last, and only for a row that would win. It costs more than the distance.
                    let row = (distance(query, &self.features[i]), i);
                    if row < best && !self.frames[i].last && allow(i) {
                        best = row;
                    }
                }
            }
        }
        (best.1 != usize::MAX).then_some(best.1 as u32)
    }
}

// Widen before subtraction: even the square of a single difference can exceed i32::MAX.
#[inline]
fn distance(query: &[i16; 32], row: &[i16; 32]) -> i64 {
    let mut sum = 0;
    for i in 0..32 {
        let d = i64::from(query[i]) - i64::from(row[i]);
        sum += d * d;
    }
    sum
}

#[inline]
fn bound(query: &[i16; 32], [low, high]: &[[i16; 32]; 2]) -> i64 {
    let mut sum = 0;
    for i in 0..32 {
        let near = query[i].max(low[i]).min(high[i]);
        let d = i64::from(query[i]) - i64::from(near);
        sum += d * d;
    }
    sum
}

#[test]
fn the_spring_halves_the_error_at_a_fifth_of_a_second() {
    assert_eq!(spring(0.), (1., 0.));
    assert!((spring(0.2).0 - 0.5).abs() < 1e-12);
    // The derivative of carried distance is the fraction of the initial velocity still left.
    let speed = (spring(0.20001).1 - spring(0.19999).1) / 0.00002;
    assert!((speed - 0.5).abs() < 1e-8);
}

#[cfg(test)]
thread_local! {
    pub(super) static SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The small boxes whose rows were compared.
    pub(super) static BOXES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
