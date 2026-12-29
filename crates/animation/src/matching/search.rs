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
    pub(super) fn stops(&self) -> bool {
        let still = |(v, turn): (Vec3, f64)| v.x == 0. && v.z == 0. && turn == 0.;
        match self.path {
            Some(path) => path.into_iter().all(still),
            None => still((self.speed, self.heading)),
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
        self.nearest(query, current, |_| true)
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
            if let Some(brake) = self.nearest(query, current, |i| self.slows(i) && fits(i)) {
                return Some(brake);
            }
            if !self.can_stop(best as usize) {
                // With nothing that fits, an idle too short to search again still beats
                // going on. Take what covers less than half the ground of the best row.
                let calmer = |i| self.drift(i) < 0.25 * limit;
                return self
                    .nearest(query, current, fits)
                    .or_else(|| self.nearest(query, current, calmer))
                    .or(Some(best));
            }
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

    // A step can begin with a sway or a rock back onto the supporting
    // foot. Check each possible cut up to the next scheduled search.
    // Less than half the mean progress along the step counts as a lead-in.
    pub(super) fn lead_in(&self, i: usize) -> bool {
        let Some(rows) = self.frames.get(i..=i + 30) else { return false };
        let start = &rows[0];
        let delta = |ahead: usize| {
            let end = &rows[ahead];
            Vec3::new(end.root.x - start.root.x, end.yaw - start.yaw, end.root.z - start.root.z)
        };
        let step = delta(30);
        let span = step.dot(step);
        (1..=ROWS).any(|n| delta(n).dot(step) * 60. < span * n as f64)
    }

    // Compare full steps from their selected rows, not the remaining distance,
    // which changes every tick. Otherwise a tiny speed change can switch two
    // different wind-ups back and forth without ever getting to the stride.
    pub(super) fn closer_pace(&self, from: usize, next: usize, wish: &Wish) -> bool {
        // A request to turn while moving does not request a faster step.
        let horizontal = |p: Vec3| Vec3::new(p.x, 0., p.z).length();
        // At a metre's reach a turn can cover more than the step itself.
        // Unwrap successive waypoints so a turn past pi keeps its direction.
        let (offset, heading) = if let Some(path) = wish.path {
            let mut angle = 0.;
            for (_, yaw) in path {
                angle += (yaw - angle + PI).rem_euclid(TAU) - PI;
            }
            (path[2].0, angle)
        } else {
            (wish.speed, (wish.heading + PI).rem_euclid(TAU) - PI)
        };
        let distance = horizontal(offset);
        // Count distance and heading errors separately. If a set offers no
        // turn, the common error cancels and acceleration still works.
        let pace = |i: usize| {
            let start = self.frames.get(i)?;
            let end = self.frames.get(i + 30).filter(|f| f.clip == start.clip)?;
            let walked = horizontal(end.root - start.root);
            let turned = f64::from(end.yaw - start.yaw);
            Some((walked, turned))
        };
        let (Some((walk, turn)), Some((next_walk, next_turn))) = (pace(from), pace(next)) else { return false };
        // Judge the net gain, including what the new take loses on
        // the other axis. An unchanged turn cannot mask an acceleration.
        let gain = |want: f64, a: f64, b: f64| (want - a).abs() - (want - b).abs();
        let forward = gain(distance, walk, next_walk);
        let angular = gain(heading, turn, next_turn);
        let scale = if forward >= angular { walk.max(next_walk) } else { turn.abs().max(next_turn.abs()) };
        forward + angular > scale * EVERY as f64 * Tick::DT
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

    pub(super) fn can_stop(&self, i: usize) -> bool {
        self.room_to_search(i) || self.still(i)
    }

    pub(super) fn room_to_search(&self, i: usize) -> bool {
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

    fn nearest(&self, query: &[i16; 32], current: Option<u32>, allow: impl Fn(usize) -> bool) -> Option<u32> {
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
            if self.large.get(start / LARGE).is_some_and(|b| (bound(query, b), start) >= best) {
                continue;
            }
            for first in (start..(start + LARGE).min(n)).step_by(SMALL) {
                if self.small.get(first / SMALL).is_some_and(|b| (bound(query, b), first) >= best) {
                    continue;
                }
                for i in first..(first + SMALL).min(n) {
                    if !self.frames[i].last && allow(i) {
                        best = best.min((distance(query, &self.features[i]), i));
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
}
