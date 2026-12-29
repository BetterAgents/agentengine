//! The feet and hips are taken as they are. The path and heading are those the figure wants.
use super::{Motions, Wish};
use crate::space::{self, By};
use agentengine_core::math::real;
use agentengine_core::{Quat, Tick, Vec3};
use std::f64::consts::{PI, TAU};

const UNIT: f32 = 4096.0;
const SMALL: usize = 16;
const LARGE: usize = 64;
pub(super) const EVERY: u64 = 6;
const ROWS: usize = (EVERY * 30).div_ceil(Tick::RATE as u64) as usize;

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

    /// At a forced exit the last eligible row can otherwise win over and over, playing
    /// just one recorded interval. Prefer enough room to reach the next regular search,
    /// also when the closest two ends belong to different clips. Short sets still play.
    pub(super) fn choose(&self, query: &[i16; 32], current: Option<u32>, stop: bool) -> Option<u32> {
        let best = self.search(query, current)?;
        let end = current.and_then(|i| self.frames.get(i as usize)).is_some_and(|f| f.last);
        if (end || stop) && !self.room(best as usize) && !self.still(best as usize) {
            return self.nearest(query, current, self.alternative(best as usize, stop)).or(Some(best));
        }
        Some(best)
    }

    /// A longer run can replace a step only when it makes progress the same way.
    /// The six offset lanes share a scale. Subtract the origin in those units
    /// before comparing directions, as a set may contain mostly forward motion.
    pub(super) fn alternative(&self, best: usize, stop: bool) -> impl Fn(usize) -> bool + '_ {
        let moving = !stop && self.moves(best);
        // A turn in place has no offset. Keep the sign of the turn instead.
        let turn = |i: usize| {
            let a = &self.frames[i];
            self.frames.get(i + ROWS).filter(|b| b.clip == a.clip && b.root == a.root).map_or(0., |b| b.yaw - a.yaw)
        };
        let yaw = turn(best);
        let zero: [i32; 6] = std::array::from_fn(|k| {
            let [mean, scale] = self.scale[15 + k];
            i32::from((-UNIT * mean / scale).round() as i16)
        });
        let path =
            move |i: usize| -> [i32; 6] { std::array::from_fn(|k| i32::from(self.features[i][15 + k]) - zero[k]) };
        let step = path(best);
        move |i| {
            if !self.room(i) {
                return stop && self.still(i);
            }
            if !moving {
                return true;
            }
            if yaw != 0. {
                return yaw * turn(i) > 0.;
            }
            self.moves(i)
                && (step == [0; 6]
                    || step.into_iter().zip(path(i)).map(|(a, b)| i64::from(a) * i64::from(b)).sum::<i64>() > 0)
        }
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

    pub(super) fn room(&self, i: usize) -> bool {
        self.frames.get(i + ROWS).is_some_and(|later| later.clip == self.frames[i].clip && !later.last)
    }

    /// Look only as far as playback can get before the next scheduled search.
    /// A weight transfer in place cannot replace a step or a turn.
    pub(super) fn moves(&self, i: usize) -> bool {
        let start = &self.frames[i];
        self.frames[i + 1..]
            .iter()
            .take(ROWS)
            .take_while(|f| f.clip == start.clip)
            .any(|f| f.root != start.root || f.yaw != start.yaw)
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
