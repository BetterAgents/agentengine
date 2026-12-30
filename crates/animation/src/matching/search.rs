//! The feet and hips are taken as they are. The path and heading are those the figure wants.
use super::speeds::{Aim, Span, Speeds};
use super::{Frame, Motions, Wish};
use crate::space::{self, By};
use agentengine_core::math::real;
use agentengine_core::{Quat, Tick, Vec3};
use std::f64::consts::{PI, TAU};

// Treat the same millimetre of recorded sway as quiet on selection,
// continuation and restart. Displacements include yaw at a metre's reach.
pub(super) const SWAY_SQUARED: f32 = 0.001 * 0.001;
/// Rows a second.
pub(super) const HZ: f64 = 30.;
const UNIT: f32 = 4096.0;
pub(super) const SMALL: usize = 16;
pub(super) const LARGE: usize = 64;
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
    /// The same wish for a figure so many times as large as the recorded one, in the size of the recordings.
    pub(super) fn of_size(mut self, size: f64) -> Self {
        if size != 1. {
            let scale = (1. / size) as f32;
            self.speed = self.speed.by(scale);
            if let Some(path) = &mut self.path {
                path.iter_mut().for_each(|(offset, _)| *offset = offset.by(scale));
            }
        }
        self
    }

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
        self.query_at(current, Aim { wish, speeds: None }, 1.)
    }

    /// The speed over the ground with which the path of the wish begins. Where the game moves the figure it goes as
    /// the wish says already, however fast its legs are at the moment.
    pub(super) fn start(&self, row: u32, aim: Aim<'_>, haste: f64) -> Vec3 {
        if aim.speeds.is_some() && !aim.wish.stops() { aim.wish.speed } else { self.velocity(row).by(haste as f32) }
    }

    /// As [`Self::query`], for a figure that plays the current frame so much quicker.
    pub(super) fn query_at(&self, current: Option<u32>, aim: Aim<'_>, haste: f64) -> [i16; 32] {
        let mut row = [0; 32];
        if let Some(now) = current.and_then(|i| self.features.get(i as usize)) {
            row[..15].copy_from_slice(&now[..15]);
            for (lane, x) in row.iter_mut().enumerate().take(15).skip(6) {
                *x = self.quicker(lane, *x, haste).clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            }
        }
        let velocity = current.map_or(Vec3::ZERO, |i| self.start(i, aim, haste));
        for (k, (offset, heading)) in aim.wish.search_trajectory(velocity).into_iter().enumerate() {
            let (s, c) = real::sincosf(heading as f32);
            for (at, x) in [(15, offset.x), (16, offset.z), (21, -s), (22, -c)] {
                row[at + 2 * k] = self.lane(at + 2 * k, x);
            }
        }
        row
    }

    pub(super) fn lane(&self, lane: usize, x: f32) -> i16 {
        let [mean, scale] = self.scale[lane];
        (UNIT * (x - mean) / scale).round() as i16
    }

    /// Where 0 m or 0 m/s is in the units of a lane, counted down from its mean.
    pub(super) fn zero(&self, lane: usize) -> f64 {
        let [mean, scale] = self.scale[lane].map(f64::from);
        f64::from(UNIT) * mean / scale
    }

    /// A recorded speed as it is when the step is played so much quicker.
    fn quicker(&self, lane: usize, x: i16, haste: f64) -> i64 {
        if haste == 1. {
            return x.into();
        }
        quicker(x, self.zero(lane), haste)
    }

    /// Where a row that is played so much quicker leads in one, two or three thirds of a second, for the lanes 15 and 16
    /// plus twice the `third` from 0, and its yaw there unless that is recorded. It then comes further along its
    /// recording in the same time, on the same bends. Longer steps instead would make a brake look like a walk.
    fn place(&self, i: usize, third: usize, haste: f64, turned: (f32, f32)) -> ([i64; 2], Option<f32>) {
        let lanes = [15, 16].map(|lane| lane + 2 * third);
        if haste == 1. {
            return (lanes.map(|lane| self.features[i][lane].into()), None);
        }
        let (root, yaw) = self.later(i, 10. * (third + 1) as f64 * haste);
        let [x, z] = self.offset(i, root, turned);
        ([self.lane(lanes[0], x).into(), self.lane(lanes[1], z).into()], Some(yaw))
    }

    /// Its heading there, for the lanes 21 and 22.
    fn facing(&self, i: usize, third: usize, yaw: Option<f32>) -> [i64; 2] {
        let lanes = [21, 22].map(|lane| lane + 2 * third);
        let Some(yaw) = yaw else { return lanes.map(|lane| self.features[i][lane].into()) };
        let (s, c) = real::sincosf(yaw - self.frames[i].yaw);
        [self.lane(lanes[0], -s).into(), self.lane(lanes[1], -c).into()]
    }

    /// How far a place is to the side and back from that of a row, with the sine and cosine of its yaw turned back.
    pub(super) fn offset(&self, i: usize, place: Vec3, (sin, cos): (f32, f32)) -> [f32; 2] {
        let offset = place - self.frames[i].root;
        [cos * offset.x + sin * offset.z, cos * offset.z - sin * offset.x]
    }

    /// A row as it looks when it is played so much quicker.
    pub(super) fn seen(&self, i: usize, haste: f64) -> [i64; 27] {
        let (row, turned) = (&self.features[i], real::sincosf(-self.frames[i].yaw));
        let way = [0, 1, 2].map(|third| {
            let ([x, z], yaw) = self.place(i, third, haste, turned);
            let [s, c] = self.facing(i, third, yaw);
            [x, z, s, c]
        });
        std::array::from_fn(|k| match k {
            0..6 => row[k].into(),
            6..15 => self.quicker(k, row[k], haste),
            15..21 => way[(k - 15) / 2][(k - 15) % 2],
            _ => way[(k - 21) / 2][2 + (k - 21) % 2],
        })
    }

    /// The best eligible row. With a current row, `feel` discounts its cost by up to one squared spread.
    /// Ties go to the lower row, including ties with the discounted cost.
    pub fn search(&self, query: &[i16; 32], current: Option<u32>) -> Option<u32> {
        self.nearest(query, current, None, None, |_| true)
    }

    /// On a stop, prefer a recorded pause or a stride that slows down. Leave
    /// room to search again before the tail unless that tail is at rest.
    pub(super) fn choose(&self, query: &[i16; 32], current: Option<u32>, stop: bool) -> Option<u32> {
        let best = self.search(query, current)?;
        if stop && (!self.can_stop(best as usize) || !self.slows(best as usize)) {
            // Room for another search is useful only if the replacement brings
            // the path at least as close to rest. Ignore the current pose and momentum.
            let limit = self.drift(best as usize);
            let fits = |i| self.can_stop(i) && self.drift(i) <= limit;
            // The way of the whole second is a part of the drift.
            let within = |limit: f32| Some((Vec3::ZERO, f64::from(limit).sqrt()));
            if let Some(brake) = self.nearest(query, current, None, within(limit), |i| self.slows(i) && fits(i)) {
                return Some(brake);
            }
            // Even an idle too short to search again beats going on, also while the best
            // row still has room. Take what covers less than half the ground of that row.
            if let Some(calmer) =
                self.nearest(query, current, None, within(0.25 * limit), |i| self.drift(i) < 0.25 * limit)
            {
                return Some(calmer);
            }
            if !self.can_stop(best as usize) {
                return self.nearest(query, current, None, within(limit), fits).or(Some(best));
            }
        }
        Some(best)
    }

    /// As [`Self::choose`], with each row as fast as it would be played.
    pub(super) fn best(&self, query: &[i16; 32], current: Option<u32>, aim: Aim<'_>) -> Option<u32> {
        match aim.speed() {
            None => self.choose(query, current, aim.wish.stops()),
            speed => self.nearest(query, current, speed, None, |_| true),
        }
    }

    /// As [`Self::best`]. From a stand each step costs more in the feet and hips than a slow path
    /// can win back. If the best row all but ignores a wish that moves, take one that answers it.
    /// To find that there is none takes a look at every row, so `insist` says when it is worth it.
    pub(super) fn answer(&self, query: &[i16; 32], current: Option<u32>, aim: Aim<'_>, insist: bool) -> Option<u32> {
        #[cfg(test)]
        SEARCHES.set(SEARCHES.get() + 1);
        let wish = aim.wish;
        let best = self.best(query, current, aim)?;
        let (wanted, path) = (wish.second(), wish.path.is_some());
        let second = |i: usize| self.second(i, aim.haste(i));
        let (asked, end) = (wanted.length(), second(best as usize));
        if insist && !wish.stops() && end.length() < 0.25 * asked && miss(end, wanted, path) > 0.75 * asked {
            #[cfg(test)]
            INSISTS.set(INSISTS.get() + 1);
            let near = |i: usize| miss(second(i), wanted, path) < 0.5 * asked;
            return self.nearest(query, current, aim.speed(), Some((wanted, 0.5 * asked)), near).or(Some(best));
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

    // Where a row that is played so much quicker leads in a second, in its own space: to the side, the turn at a
    // metre's reach, back.
    fn second(&self, i: usize, haste: f64) -> Vec3 {
        let (step, turned) = self.leads(i, HZ * haste);
        Vec3::new(step.x, turned, step.z)
    }

    /// Where the recording is so many rows after this one, in the space of this one, and how far it has turned.
    pub(super) fn leads(&self, i: usize, rows: f64) -> (Vec3, f32) {
        let (start, (root, yaw)) = (&self.frames[i], self.later(i, rows));
        let back = Quat::from_axis_angle(Vec3::UP, -f64::from(start.yaw));
        (space::turn(back, root - start.root), yaw - start.yaw)
    }

    /// The place and the heading so many rows after this one. A recording ends with its clip.
    pub(super) fn later(&self, i: usize, rows: f64) -> (Vec3, f32) {
        let start = &self.frames[i];
        let (whole, part) = (rows as usize, rows.fract() as f32);
        // The clips lie one after the other, so only near the end of one the rows have to be counted.
        let row = |ahead: usize| self.frames.get(i + ahead).filter(|row| row.clip == start.clip);
        let end = row(whole).unwrap_or_else(|| {
            self.frames[i..].iter().take(whole).take_while(|row| row.clip == start.clip).last().unwrap_or(start)
        });
        match row(whole + 1).filter(|_| part > 0.) {
            Some(next) => (space::mix(end.root, next.root, part), end.yaw + (next.yaw - end.yaw) * part),
            None => (end.root, end.yaw),
        }
    }

    /// The slowest wish in m/s that [`Self::answer`] has a row for, forward, back, left and right.
    pub(super) fn slowest(&self, speeds: Option<&Speeds>) -> [Option<f32>; 4] {
        [Vec3::FORWARD, Vec3::BACK, Vec3::LEFT, Vec3::RIGHT].map(|way| {
            (1..100).map(|tenths| tenths as f32 / 10.).find(|&speed| {
                let wish = Wish { speed: way.by(speed), ..Wish::default() };
                let (wanted, aim) = (wish.second(), Aim { wish: &wish, speeds });
                let ends = |i: usize| self.second(i, aim.haste(i));
                let mut rows = (0..self.frames.len()).filter(|&i| !self.frames[i].last);
                rows.any(|i| miss(ends(i), wanted, false) < 0.5 * wanted.length())
            })
        })
    }

    /// Whether `next` ends its second clearly closer to the wish than the `running` step ends its own.
    /// Both count from the row they start at, and the wish counts from rest, so neither the playhead
    /// nor the present speed can change the answer. Both count as recorded, so that a run need not wait for a walk
    /// that is played in a hurry.
    pub(super) fn gains(&self, running: usize, next: usize, wish: &Wish) -> bool {
        let (old, new) = (self.second(running, 1.), self.second(next, 1.));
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

    // What a row costs as fast as it would be played, or anything above `limit` if that is more.
    pub(super) fn cost(&self, query: &[i16; 32], i: usize, (speed, speeds): (f64, &Speeds), limit: i64) -> i64 {
        let miss = |k: usize, x: i64| (i64::from(query[k]) - x).pow(2);
        let row = &self.features[i];
        // Where the feet are is the same at any speed, and tells most rows apart.
        let mut sum = apart(query, row, row);
        if sum > limit {
            return sum;
        }
        sum += speeds.price(i, speed);
        if sum > limit {
            return sum;
        }
        let haste = speeds.haste(i, speed);
        for (k, zero) in (6..15).zip(speeds.zeros) {
            sum += miss(k, quicker(row[k], zero, haste));
        }
        if sum > limit {
            return sum;
        }
        let turned = real::sincosf(-self.frames[i].yaw);
        // The end of the second tells the most, and the place more than the heading.
        for third in [2, 1, 0] {
            let lane = 2 * third;
            let ([x, z], yaw) = self.place(i, third, haste, turned);
            sum += miss(15 + lane, x) + miss(16 + lane, z);
            if sum > limit {
                break;
            }
            let [s, c] = self.facing(i, third, yaw);
            sum += miss(21 + lane, s) + miss(22 + lane, c);
        }
        sum
    }

    // No row of a box costs less, as fast as it would be played, or else the box costs more than `limit`.
    pub(super) fn least(&self, query: &[i16; 32], lanes: &[[i16; 32]; 2], span: &Span, speed: f64, limit: i64) -> i64 {
        let [low, high] = lanes;
        let miss = |k: usize, from: i64, to: i64| {
            let x = i64::from(query[k]);
            (x - x.max(from).min(to)).pow(2)
        };
        let mut sum = apart(query, low, high);
        if sum > limit {
            return sum;
        }
        sum += span.price(speed);
        if sum > limit {
            return sum;
        }
        let haste = span.haste(speed);
        for (k, [from, to]) in [19, 20].into_iter().zip(span.ends(haste)) {
            sum += miss(k, from, to);
        }
        if sum > limit {
            return sum;
        }
        let [slow, quick] = haste;
        for k in 6..15 {
            let zero = self.zero(k);
            let [from, to] = [low[k], high[k]].map(|x| f64::from(x) + zero);
            let from = from * if from < 0. { quick } else { slow } - zero;
            let to = to * if to > 0. { quick } else { slow } - zero;
            // A little more on both sides makes up for rounding.
            sum += miss(k, limited(from.floor() - 1.), limited(to.ceil() + 1.));
        }
        sum
    }

    // Whether all rows of a box end their second farther than `reach` from a place on the ground. The height tells the
    // turn and does not count here.
    pub(super) fn misses(
        &self,
        [low, high]: &[[i16; 32]; 2],
        aim: Option<(f64, &Span)>,
        (place, reach): (Vec3, f64),
    ) -> bool {
        let ends = match aim {
            None => [19, 20].map(|lane| [low[lane].into(), high[lane].into()]),
            Some((speed, span)) => span.ends(span.haste(speed)),
        };
        let off = |lane: usize, x: f64, [from, to]: [i64; 2]| {
            let [mean, scale] = self.scale[lane].map(f64::from);
            let unit = scale / f64::from(UNIT);
            // A little more on both sides makes up for rounding. What lies beyond the largest number has no limit.
            let more = unit + 0.001;
            let from = if from > i16::MIN.into() { from as f64 * unit + mean - more } else { f64::MIN };
            let to = if to < i16::MAX.into() { to as f64 * unit + mean + more } else { f64::MAX };
            x - x.max(from).min(to)
        };
        real::hypot(off(19, place.x(), ends[0]), off(20, place.z(), ends[1])) > reach
    }

    // The cheapest row that `allow` takes. It takes none that ends its second farther from a place than `within` says,
    // so the boxes without such a row need no look.
    fn nearest(
        &self,
        query: &[i16; 32],
        current: Option<u32>,
        speed: Option<(f64, &Speeds)>,
        within: Option<(Vec3, f64)>,
        allow: impl Fn(usize) -> bool,
    ) -> Option<u32> {
        let cost = |i: usize, limit: i64| match speed {
            None => distance(query, &self.features[i]),
            Some(speed) => self.cost(query, i, speed, limit),
        };
        // A box that is not there can hold the best row.
        let bound = |lanes: Option<&[[i16; 32]; 2]>, span: Option<&Span>, limit: i64| {
            let Some(lanes) = lanes else { return 0 };
            let aim = match (speed, span) {
                (None, _) => None,
                (Some((speed, _)), Some(span)) => Some((speed, span)),
                _ => return 0,
            };
            if within.is_some_and(|within| self.misses(lanes, aim, within)) {
                return i64::MAX;
            }
            aim.map_or_else(|| bound(query, lanes), |(speed, span)| self.least(query, lanes, span, speed, limit))
        };
        let large = |start: usize, limit: i64| {
            let n = start / LARGE;
            bound(self.large.get(n), speed.and_then(|(_, speeds)| speeds.large.get(n)), limit)
        };
        let small = |first: usize, limit: i64| {
            let n = first / SMALL;
            bound(self.small.get(n), speed.and_then(|(_, speeds)| speeds.small.get(n)), limit)
        };
        let n = self.frames.len().min(self.features.len());
        // Above every cost, and below the bound of a box without a row that will do.
        let mut best = (i64::MAX - 1, usize::MAX);
        if let Some(i) = current.map(|i| i as usize).filter(|&i| i < n && !self.frames[i].last && allow(i)) {
            let stay = (self.feel.clamp(0., 1.) * UNIT * UNIT).round() as i64;
            best = (cost(i, i64::MAX) - stay, i);
        }
        // Every row in a box is at least as far as its nearest point. Include the first index in the
        // comparison: the current frame can be later than a tying row in a box we have yet to visit.
        let look = |start: usize, mut best: (i64, usize)| {
            for first in (start..(start + LARGE).min(n)).step_by(SMALL) {
                if (small(first, best.0), first) >= best {
                    continue;
                }
                #[cfg(test)]
                BOXES.set(BOXES.get() + 1);
                for i in first..(first + SMALL).min(n) {
                    // Ask last, and only for a row that would win. It costs more than the distance.
                    let row = (cost(i, best.0), i);
                    if row < best && !self.frames[i].last && allow(i) {
                        best = row;
                    }
                }
            }
            best
        };
        // Look first where the best row can be nearest. Then most other boxes cannot hold a better one, and few rows
        // have to be worked out at their speed.
        let mut bounds = Vec::new();
        if speed.is_some() {
            let mut nearest = (best.0, usize::MAX);
            bounds.extend((0..n).step_by(LARGE).map(|start| {
                let least = large(start, nearest.0);
                nearest = nearest.min((least, start));
                least
            }));
            if nearest.1 != usize::MAX {
                best = look(nearest.1, best);
            }
        }
        for start in (0..n).step_by(LARGE) {
            if (0, start) >= best {
                break;
            }
            // The first bound may have ended early, so it only tells which boxes are out.
            let out = bounds.get(start / LARGE).is_some_and(|&least| (least, start) >= best);
            if !out && (large(start, best.0), start) < best {
                best = look(start, best);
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

/// Far beyond every number of a lane, and so little that the sum of all squares fits.
fn limited(x: f64) -> i64 {
    x.clamp(-268_435_456., 268_435_456.) as i64
}

/// A recorded speed played so much quicker, where `zero` is as in [`Motions::zero`].
#[inline]
fn quicker(x: i16, zero: f64, haste: f64) -> i64 {
    limited((haste * (f64::from(x) + zero) - zero).round())
}

/// The same from where the feet are to the nearest point between two rows.
#[inline]
fn apart(query: &[i16; 32], low: &[i16; 32], high: &[i16; 32]) -> i64 {
    let mut sum = 0;
    for i in 0..6 {
        let near = query[i].max(low[i]).min(high[i]);
        let d = i64::from(query[i]) - i64::from(near);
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
    pub(super) static INSISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
