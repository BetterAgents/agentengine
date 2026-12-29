//! A way around the edge of an unmarked wall. Keep the bracket as well as
//! the result: even a one-ray allowance can eventually finish the search.
use super::rays::{Exhausted, Rays};
use super::space::{ABOVE, ASIDE};
use super::ways::{Finder, Route};
use agentengine_core::{Aabb, Vec3};
use agentengine_reflect::Wall;

/// A search for one source, including its last clear edge.
#[derive(Default)]
pub struct Gaps {
    search: Option<Search>,
}

struct Search {
    wall: Wall,
    ear: Vec3,
    sound: Vec3,
    /// Includes failed trials and the legs of a partly checked gap.
    tested: Aabb,
    /// Just before and behind the obstruction on the original line.
    ends: [Vec3; 2],
    /// One candidate between two solids, checked like any other trial.
    slit: Option<[Vec3; 2]>,
    side: Vec3,
    /// Next offset to try, in ascending order of distance.
    aside: usize,
    above: usize,
    /// The last blocked and the first clear offsets in metres, along this axis.
    axis: usize,
    /// Where the last blocked trial hit the wall, on each side and above.
    /// Keep its leg and fraction so the bend lies on the clear trial.
    edge: [Option<(usize, f64)>; 3],
    /// A coarse step can go all the way past a narrow slit. When the two
    /// ends hit different solids, look between them before going farther.
    obstacle: [u64; 3],
    hit: u64,
    split: u8,
    low: f64,
    high: f64,
    clear: bool,
    halves: u8,
    /// Which of the three legs is still to be tested.
    leg: u8,
    /// A trial can span several pictures. Remember the actual endpoints of
    /// the successful upper bound, even if the final midpoint was blocked.
    first: Vec3,
    checked: [Vec3; 2],
    status: Status,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Starting,
    Looking,
    Found,
    Failed,
}

impl Gaps {
    /// A new panel can block the last leg while the straight line still hits
    /// the old wall. A removed one can open a shorter way, even in a failed
    /// search. Forget the entire bracket in either case.
    pub fn invalidate(&mut self, changes: &[Aabb]) {
        if let Some(search) = &self.search
            && changes.iter().any(|bounds| bounds.intersects(search.tested))
        {
            self.search = None;
        }
    }

    /// Reuse the straight query and a nearby search in unchanged geometry.
    pub fn behind(&mut self, wall: Wall, ear: Vec3, sound: Vec3, flat: bool) {
        if let Some(search) = &mut self.search
            && search.wall.entity == wall.entity
            && search.wall.unit == wall.unit
            && ear.distance_to(search.ear) < 0.25 * f64::from(wall.unit)
            && sound.distance_to(search.sound) < 0.25 * f64::from(wall.unit)
            // Stepping back out from behind a post can reopen the last leg.
            && (search.status != Status::Failed || (search.ear, search.sound) == (ear, sound))
        {
            search.wall = wall;
            return;
        }
        self.search = Some(Search::new(wall, ear, sound, flat));
    }

    /// Only a finished search should give way to a more expensive finder.
    pub fn failed(&self) -> bool {
        self.search.as_ref().is_some_and(|search| search.status == Status::Failed)
    }

    /// After `behind`, an unchanged result needs no share of this picture.
    pub fn needs_checks(&self, ear: Vec3, sound: Vec3) -> bool {
        self.search.as_ref().is_some_and(|search| match search.status {
            Status::Starting | Status::Looking => true,
            Status::Found => search.checked != [ear, sound],
            Status::Failed => false,
        })
    }
}

impl Search {
    fn new(wall: Wall, ear: Vec3, sound: Vec3, flat: bool) -> Self {
        let length = ear.distance_to(sound) as f32;
        let ahead = ear.direction_to(sound);
        let side = if flat { Vec3::new(-ahead.y, ahead.x, 0.) } else { ahead.cross(Vec3::UP) };
        let side = if side.length_squared() < 1e-6 { Vec3::RIGHT } else { side.normalized() };
        let before = (wall.near - 0.2 * wall.unit).max(0.);
        let behind = (length - wall.far + 0.2 * wall.unit).min(length);
        let mut search = Self {
            wall,
            ear,
            sound,
            tested: Aabb::new(ear, Vec3::ZERO).expand(sound),
            ends: [before, behind].map(|d| ear + ahead * f64::from(d)),
            side,
            slit: None,
            aside: 0,
            above: if flat { ABOVE.len() } else { 0 },
            axis: 0,
            edge: [None; 3],
            obstacle: [wall.entity; 3],
            hit: wall.entity,
            split: 0,
            low: 0.,
            high: 0.,
            clear: false,
            halves: 0,
            leg: 0,
            first: ear,
            checked: [ear, sound],
            status: Status::Starting,
        };
        search.next();
        search
    }

    fn next(&mut self) {
        let aside = ASIDE.get(self.aside / 2).copied().unwrap_or(f64::INFINITY);
        let above = ABOVE.get(self.above).copied().unwrap_or(f64::INFINITY);
        if above < aside {
            self.axis = 2;
            self.low = if self.above == 0 { 0. } else { ABOVE[self.above - 1] };
            self.high = above;
            self.above += 1;
        } else if aside.is_finite() {
            self.axis = self.aside % 2;
            self.low = if self.aside < 2 { 0. } else { ASIDE[self.aside / 2 - 1] };
            self.high = aside;
            self.aside += 1;
        } else {
            self.status = Status::Failed;
        }
    }

    /// A slanted trial can miss a narrow opening between adjacent panels.
    /// Try crossing the wall squarely first, on the nearer side of the gap.
    fn between_panels(&self, ask: &Rays) -> Option<[Vec3; 2]> {
        let unit = f64::from(ask.metre);
        let hit = self.ear + self.ear.direction_to(self.sound) * f64::from(self.wall.near);
        let mut solid = None;
        ask.walls_in(Aabb::new(hit, Vec3::ZERO).grow(0.001 * unit), |(_, entity), _, bounds| {
            if entity.to_bits() == self.wall.entity {
                solid = Some(bounds);
            }
        });
        let bounds = solid?;
        let other = if ask.flat { Vec3::UP } else { Vec3::BACK };
        let (along, normal) = if bounds.size.dot(Vec3::RIGHT) < bounds.size.dot(other) {
            (other, Vec3::RIGHT)
        } else {
            (Vec3::RIGHT, other)
        };
        let depth = (self.sound - self.ear).dot(normal);
        let t = (bounds.get_center() - self.ear).dot(normal) / depth;
        if !(0.0..1.).contains(&t) {
            return None;
        }
        let middle = self.ear.lerp(self.sound, t);
        let reach = ASIDE[ASIDE.len() - 1] * unit;
        let across = normal * (0.5 * bounds.size.dot(normal) + 0.001 * unit);
        let half = along * reach;
        let area = Aabb::new(middle - half - across, (half + across) * 2.);
        // Only the trial belongs in the invalidation box. A moving panel
        // at the far end of this scan must not restart an unrelated search.
        let mut best = None;
        super::ways::gaps_between(ask, area, middle, half, across, |lo, hi| {
            // Only a gap between two actual solids can be skipped by a
            // coarse step. Leave free ends to the normal edge search.
            let width = (hi - lo) * reach / unit;
            if lo <= -1. || hi >= 1. || !(0.001..ASIDE[0]).contains(&width) {
                return;
            }
            let pad = 0.00025 * unit / reach;
            let at = 0f64.clamp(lo + pad, hi - pad);
            if best.is_none_or(|old: f64| at.abs() < old.abs()) {
                best = Some(at);
            }
        });
        let bend = middle + half * best?;
        let step = across * depth.signum();
        Some([bend - step, bend + step])
    }

    fn points(&self, offset: f64) -> [Vec3; 2] {
        if let Some(points) = self.slit {
            return points;
        }
        let axis = [self.side, -self.side, Vec3::UP][self.axis];
        let aside = axis * (offset * f64::from(self.wall.unit));
        self.ends.map(|point| point + aside)
    }

    fn clear_leg(&mut self, ask: &Rays, leg: u8, from: Vec3, to: Vec3) -> Result<bool, Exhausted> {
        let hit = ask.try_wall_between(from, to)?;
        self.tested = self.tested.expand(from).expand(to);
        let Some(wall) = hit else { return Ok(true) };
        let free = match leg {
            0 => wall.near <= 0. && wall.far > 0.,
            2 => wall.far <= 0. && wall.near > 0.,
            _ => false,
        };
        if !free {
            self.hit = wall.entity;
            // The grazing ray touches the near face. The direct ray
            // measured the depth through to the far side. Aim halfway
            // through that depth on the clear leg.
            let depth = (self.ear.distance_to(self.sound) - f64::from(self.wall.near + self.wall.far)).max(0.);
            let part = (f64::from(wall.near) + depth * 0.5) / from.distance_to(to);
            if part.is_finite() {
                self.edge[self.axis] = Some((leg as usize, part.clamp(0., 1.)));
            }
        }
        Ok(free)
    }

    /// A nearby endpoint keeps the edge, but it may have crossed a post.
    /// Spend a ray only if a wall's bounds touch the changed leg.
    fn reaches(&mut self, ask: &Rays, ear: Vec3, sound: Vec3) -> Result<bool, Exhausted> {
        let [into, out] = self.points(self.high);
        for (i, (at, from, to)) in [(ear, ear, into), (sound, out, sound)].into_iter().enumerate() {
            if at == self.checked[i] {
                continue;
            }
            let mut check = false;
            let margin = 0.001 * f64::from(ask.metre);
            let area = Aabb::new(from, Vec3::ZERO).expand(to).grow(margin);
            ask.walls_in(area, |_, _, bounds| check |= bounds.grow(margin).intersects_segment(from, to).is_some());
            if check && !self.clear_leg(ask, 2 * i as u8, from, to)? {
                return Ok(false);
            }
            self.tested = self.tested.expand(at);
            self.checked[i] = at;
        }
        Ok(true)
    }

    /// Test each leg separately. Only the ear and source may start inside
    /// something. In particular, a clear recess with a back wall is no gap.
    fn advance(&mut self, ask: &Rays, ear: Vec3, sound: Vec3) {
        if self.status == Status::Starting && ask.remaining() > 0 {
            self.slit = self.between_panels(ask);
            if let Some([into, out]) = self.slit {
                self.tested = self.tested.expand(into).expand(out);
            }
            self.status = Status::Looking;
        }
        while ask.remaining() > 0 && self.status == Status::Looking {
            let offset = if self.clear || self.split > 0 { (self.low + self.high) * 0.5 } else { self.high };
            let [into, out] = self.points(offset);
            let (from, to) = match self.leg {
                0 => (ear, into),
                1 => (into, out),
                _ => (out, sound),
            };
            let Ok(free) = self.clear_leg(ask, self.leg, from, to) else { break };
            if free && self.leg < 2 {
                if self.leg == 0 {
                    self.first = ear;
                }
                self.leg += 1;
                continue;
            }
            if free {
                self.checked = [self.first, sound];
            }
            self.leg = 0;
            if self.slit.is_some() {
                if free {
                    self.edge[self.axis] = Some((1, 0.5));
                    self.status = Status::Found;
                } else {
                    self.slit = None;
                    self.edge[self.axis] = None;
                }
                continue;
            }
            if self.clear {
                if free {
                    self.high = offset;
                } else {
                    self.low = offset;
                }
                self.halves += 1;
                if self.halves >= 5 && self.high - self.low <= 0.04 {
                    self.status = Status::Found;
                }
            } else if free {
                self.high = offset;
                self.clear = true;
            } else if self.split < 6 && (self.split > 0 || self.hit != self.obstacle[self.axis]) {
                if self.hit == self.obstacle[self.axis] {
                    self.low = offset;
                } else {
                    self.high = offset;
                }
                self.split += 1;
            } else {
                self.obstacle[self.axis] = self.hit;
                self.split = 0;
                self.next();
            }
        }
    }
}

impl Finder for Gaps {
    fn routes(&mut self, ask: &Rays, ear: Vec3, sound: Vec3, range: f32) -> Option<Route> {
        let search = self.search.as_mut()?;
        search.advance(ask, ear, sound);
        if search.status == Status::Found && !search.reaches(ask, ear, sound).ok()? {
            *search = Search::new(search.wall, ear, sound, ask.flat);
            search.advance(ask, ear, sound);
        }
        if search.status != Status::Found {
            return None;
        }
        let mut path = Route::through(ear, &search.points(search.high), sound, ask.metre, 1.)?;
        // The probe starts before the wall. On a slant even its second
        // endpoint may be in front of the opening. Aim at the edge on
        // the verified way, keeping all three legs for distance and loss.
        if let Some((leg, part)) = search.edge[search.axis] {
            let line = path.points();
            let bend = line[leg].lerp(line[leg + 1], part);
            if bend != ear && bend != sound {
                path.first = ear.direction_to(bend);
                path.last = bend.direction_to(sound);
                path.from = ear + path.first * f64::from(path.length * ask.metre);
            }
        }
        (path.length <= range).then_some(path)
    }
}

#[cfg(test)]
mod tests;
