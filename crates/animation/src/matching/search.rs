//! The feet and hips are taken as they are. The path and heading are those the figure wants.
use super::{Frame, Lead, Motions, Wish};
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
const SMALL: usize = 16;
const LARGE: usize = 64;
pub(super) const EVERY: u64 = 6;
pub(super) const ROWS: usize = (EVERY * 30).div_ceil(Tick::RATE as u64) as usize;

/// Beyond these limits a figure looks asleep or hasty, and a longer or shorter stride is the lesser evil.
const HASTE: [f64; 2] = [0.5, 2.];
/// Who goes less than so many metres in a second stands or only turns, and has no speed to compare.
const STANDS: f64 = 0.2;
/// In metres per second. Few recordings walk slower, so a slower wish has to slow one down.
const WALK: f64 = 1.2;

/// What a step is for: the wish, and who moves the figure there.
#[derive(Clone, Copy)]
pub(super) struct Aim<'a> {
    pub wish: &'a Wish,
    pub lead: Lead,
}

impl Aim<'_> {
    /// The speed that steps are made to have by playing them quicker or slower. `None` where they play as recorded.
    fn speed(&self) -> Option<f64> {
        let wanted = self.wish.path.map_or(self.wish.speed, |path| path[2].0);
        let speed = real::hypot(wanted.x(), wanted.z());
        (self.lead == Lead::Game && !self.wish.stops() && !speed.is_nan()).then_some(speed)
    }
}

/// How much quicker a step that goes `own` metres in a second is played.
fn haste(speed: Option<f64>, own: f64) -> f64 {
    speed.filter(|_| own >= STANDS).map_or(1., |speed| (speed / own).clamp(HASTE[0], HASTE[1]))
}

/// What it costs to play a step that goes `own` metres in a second quicker or slower: two spreads at twice or half its
/// speed. Without it a walk in a hurry is as good as a run, and a run in slow motion as good as a walk. A walk for a
/// slower wish costs nothing, or going and stopping in turns would be cheaper.
fn price(speed: Option<f64>, own: f64) -> i64 {
    off(haste(speed.map(|speed| speed.max(own.min(WALK))), own))
}

fn off(haste: f64) -> i64 {
    let spreads = 2. * (haste - 1. / haste) / 1.5;
    (spreads * spreads * f64::from(UNIT * UNIT)).round() as i64
}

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
        self.query_at(current, Aim { wish, lead: Lead::Clip }, 1.)
    }

    /// The speed over the ground with which the path of the wish begins. Where the game moves the figure it goes as
    /// the wish says already, however fast its legs are at the moment.
    pub(super) fn start(&self, row: u32, aim: Aim<'_>, haste: f64) -> Vec3 {
        if aim.speed().is_some() { aim.wish.speed } else { self.velocity(row).by(haste as f32) }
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

    fn lane(&self, lane: usize, x: f32) -> i16 {
        let [mean, scale] = self.scale[lane];
        (UNIT * (x - mean) / scale).round() as i16
    }

    /// Where 0 m or 0 m/s is in the units of a lane, counted down from its mean.
    fn zero(&self, lane: usize) -> f64 {
        let [mean, scale] = self.scale[lane].map(f64::from);
        f64::from(UNIT) * mean / scale
    }

    /// A recorded speed as it is when the step is played so much quicker.
    fn quicker(&self, lane: usize, x: i16, haste: f64) -> i64 {
        if haste == 1. {
            return x.into();
        }
        let zero = self.zero(lane);
        (haste * (f64::from(x) + zero) - zero).round() as i64
    }

    /// Where a row that is played so much quicker leads in one, two or three thirds of a second, and its heading there,
    /// for the lanes 15, 16, 21 and 22 plus twice the `third` from 0. It then comes further along its recording in the
    /// same time, on the same bends. Longer steps instead would make a brake look like a walk.
    fn way(&self, i: usize, third: usize, haste: f64) -> [i64; 4] {
        let lanes = [15, 16, 21, 22].map(|lane| lane + 2 * third);
        if haste == 1. {
            return lanes.map(|lane| self.features[i][lane].into());
        }
        let start = &self.frames[i];
        let (root, yaw) = self.later(i, 10. * (third + 1) as f64 * haste);
        let (offset, (sin, cos)) = (root - start.root, real::sincosf(-start.yaw));
        let (s, c) = real::sincosf(yaw - start.yaw);
        let place = [cos * offset.x + sin * offset.z, cos * offset.z - sin * offset.x, -s, -c];
        std::array::from_fn(|k| self.lane(lanes[k], place[k]).into())
    }

    /// A row as it looks when it is played so much quicker.
    pub(super) fn seen(&self, i: usize, haste: f64) -> [i64; 27] {
        let (row, way) = (&self.features[i], [0, 1, 2].map(|third| self.way(i, third, haste)));
        std::array::from_fn(|k| match k {
            0..6 => row[k].into(),
            6..15 => self.quicker(k, row[k], haste),
            15..21 => way[(k - 15) / 2][(k - 15) % 2],
            _ => way[(k - 21) / 2][2 + (k - 21) % 2],
        })
    }

    /// How many metres a row goes over the ground in the second after it, as recorded.
    fn own(&self, i: usize) -> f64 {
        let [x, z] = [19, 20].map(|lane| self.metres(lane, self.features[i][lane]));
        real::hypot(x, z)
    }

    fn metres(&self, lane: usize, x: i16) -> f64 {
        let [mean, scale] = self.scale[lane].map(f64::from);
        mean + f64::from(x) * scale / f64::from(UNIT)
    }

    /// The best eligible row. With a current row, `feel` discounts its cost by up to one squared spread.
    /// Ties go to the lower row, including ties with the discounted cost.
    pub fn search(&self, query: &[i16; 32], current: Option<u32>) -> Option<u32> {
        self.nearest(query, current, None, |_| true)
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
            if let Some(brake) = self.nearest(query, current, None, |i| self.slows(i) && fits(i)) {
                return Some(brake);
            }
            // Even an idle too short to search again beats going on, also while the best
            // row still has room. Take what covers less than half the ground of that row.
            if let Some(calmer) = self.nearest(query, current, None, |i| self.drift(i) < 0.25 * limit) {
                return Some(calmer);
            }
            if !self.can_stop(best as usize) {
                return self.nearest(query, current, None, fits).or(Some(best));
            }
        }
        Some(best)
    }

    /// As [`Self::choose`], with each row as fast as it would be played.
    pub(super) fn best(&self, query: &[i16; 32], current: Option<u32>, aim: Aim<'_>) -> Option<u32> {
        match aim.speed() {
            None => self.choose(query, current, aim.wish.stops()),
            speed => self.nearest(query, current, speed, |_| true),
        }
    }

    /// As [`Self::best`]. From a stand each step costs more in the feet and hips than a slow path
    /// can win back. If the best row all but ignores a wish that moves, take one that answers it.
    /// To find that there is none takes a look at every row, so `insist` says when it is worth it.
    pub(super) fn answer(&self, query: &[i16; 32], current: Option<u32>, aim: Aim<'_>, insist: bool) -> Option<u32> {
        #[cfg(test)]
        SEARCHES.set(SEARCHES.get() + 1);
        let (wish, speed) = (aim.wish, aim.speed());
        let best = self.best(query, current, aim)?;
        let (wanted, path) = (wish.second(), wish.path.is_some());
        let second = |i: usize| self.second(i, haste(speed, self.own(i)));
        let (asked, end) = (wanted.length(), second(best as usize));
        if insist && !wish.stops() && end.length() < 0.25 * asked && miss(end, wanted, path) > 0.75 * asked {
            #[cfg(test)]
            INSISTS.set(INSISTS.get() + 1);
            let near = |i: usize| miss(second(i), wanted, path) < 0.5 * asked;
            return self.nearest(query, current, speed, near).or(Some(best));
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
    fn later(&self, i: usize, rows: f64) -> (Vec3, f32) {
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
    pub(super) fn slowest(&self, lead: Lead) -> [Option<f32>; 4] {
        [Vec3::FORWARD, Vec3::BACK, Vec3::LEFT, Vec3::RIGHT].map(|way| {
            (1..100).map(|tenths| tenths as f32 / 10.).find(|&speed| {
                let wish = Wish { speed: way.by(speed), ..Wish::default() };
                let (wanted, speed) = (wish.second(), Aim { wish: &wish, lead }.speed());
                let ends = |i: usize| self.second(i, haste(speed, self.own(i)));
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

    /// How much quicker the step from this row is played to go as fast as the wish. The search compares it so too.
    pub(super) fn haste(&self, i: usize, aim: Aim<'_>) -> f64 {
        haste(aim.speed(), self.own(i))
    }

    pub(super) fn price(&self, i: usize, aim: Aim<'_>) -> i64 {
        price(aim.speed(), self.own(i))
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
    fn cost(&self, query: &[i16; 32], i: usize, speed: f64, limit: i64) -> i64 {
        let miss = |k: usize, x: i64| (i64::from(query[k]) - x).pow(2);
        let row = &self.features[i];
        // Where the feet are is the same at any speed, and tells most rows apart.
        let mut sum: i64 = (0..6).map(|k| miss(k, row[k].into())).sum();
        if sum > limit {
            return sum;
        }
        let own = self.own(i);
        let haste = haste(Some(speed), own);
        sum += price(Some(speed), own);
        sum += (6..15).map(|k| miss(k, self.quicker(k, row[k], haste))).sum::<i64>();
        if sum > limit {
            return sum;
        }
        // The end of the second tells the most.
        for third in [2, 1, 0] {
            let [x, z, sin, cos] = self.way(i, third, haste);
            let lane = 2 * third;
            sum += miss(15 + lane, x) + miss(16 + lane, z) + miss(21 + lane, sin) + miss(22 + lane, cos);
            if sum > limit {
                break;
            }
        }
        sum
    }

    // No row of a box costs less, as fast as it would be played. The path is left out: it depends on the haste of each.
    fn least(&self, query: &[i16; 32], [low, high]: &[[i16; 32]; 2], speed: f64) -> i64 {
        // The shortest and the longest way that a row of this box can go in a second.
        let ways = [19, 20].map(|lane| [low, high].map(|row| self.metres(lane, row[lane])));
        let near = ways.map(|[a, b]| a.max(-b).max(0.));
        let far = ways.map(|[a, b]| b.max(-a));
        let [near, far] = [near, far].map(|[x, z]| real::hypot(x, z));
        // One that stands plays as recorded. A little more on both sides makes up for rounding.
        let between = |speed: f64| {
            let [slow, quick] = [far, near.max(STANDS)].map(|own| haste(Some(speed), own));
            let still = if near < STANDS { 1. } else { quick };
            (0.999 * slow.min(still), 1.001 * quick.max(still))
        };
        let (slow, quick) = between(speed);
        // The price falls to nothing where the haste is 1, and a walk that is slowed down has none.
        let (low_price, high_price) = (between(speed.max(far.min(WALK))).0, between(speed.max(near.min(WALK))).1);
        let mut sum = off(1f64.clamp(low_price, high_price));
        for k in 0..15 {
            let (mut a, mut b) = (i64::from(low[k]), i64::from(high[k]));
            if k >= 6 {
                let zero = self.zero(k);
                let [from, to] = [low[k], high[k]].map(|x| f64::from(x) + zero);
                a = (from * if from < 0. { quick } else { slow } - zero).floor() as i64 - 1;
                b = (to * if to > 0. { quick } else { slow } - zero).ceil() as i64 + 1;
            }
            let x = i64::from(query[k]);
            sum += (x - x.max(a).min(b)).pow(2);
        }
        sum
    }

    fn nearest(
        &self,
        query: &[i16; 32],
        current: Option<u32>,
        speed: Option<f64>,
        allow: impl Fn(usize) -> bool,
    ) -> Option<u32> {
        let cost = |i: usize, limit: i64| match speed {
            None => distance(query, &self.features[i]),
            Some(speed) => self.cost(query, i, speed, limit),
        };
        let bound = |lanes: &[[i16; 32]; 2]| match speed {
            None => bound(query, lanes),
            Some(speed) => self.least(query, lanes, speed),
        };
        let n = self.frames.len().min(self.features.len());
        let mut best = (i64::MAX, usize::MAX);
        if let Some(i) = current.map(|i| i as usize).filter(|&i| i < n && !self.frames[i].last && allow(i)) {
            let stay = (self.feel.clamp(0., 1.) * UNIT * UNIT).round() as i64;
            best = (cost(i, i64::MAX) - stay, i);
        }
        // Every row in a box is at least as far as its nearest point. Include the first index in the
        // comparison: the current frame can be later than a tying row in a box we have yet to visit.
        for start in (0..n).step_by(LARGE) {
            if (0, start) >= best {
                break;
            }
            if self.large.get(start / LARGE).is_some_and(|b| (bound(b), start) >= best) {
                continue;
            }
            for first in (start..(start + LARGE).min(n)).step_by(SMALL) {
                if self.small.get(first / SMALL).is_some_and(|b| (bound(b), first) >= best) {
                    continue;
                }
                for i in first..(first + SMALL).min(n) {
                    // Ask last, and only for a row that would win. It costs more than the distance.
                    let row = (cost(i, best.0), i);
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
    pub(super) static INSISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
