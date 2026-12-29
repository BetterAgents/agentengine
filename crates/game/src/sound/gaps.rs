//! A way around the edge of an unmarked wall. Keep the bracket as well as
//! the result: even a one-ray allowance can eventually finish the search.
use super::rays::Rays;
use super::space::{ABOVE, ASIDE};
use super::ways::{Finder, Route};
use agentengine_core::Vec3;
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
    /// Just before and behind the obstruction on the original line.
    ends: [Vec3; 2],
    side: Vec3,
    /// Next offset to try, in ascending order of distance.
    aside: usize,
    above: usize,
    /// The last blocked and the first clear offsets in metres, along this axis.
    axis: Vec3,
    low: f64,
    high: f64,
    clear: bool,
    halves: u8,
    /// Which of the three legs is still to be tested.
    leg: u8,
    status: Status,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Looking,
    Found,
    Checking,
    Failed,
}

impl Gaps {
    /// Reuse the straight query. A change of shape invalidates even a failed
    /// search. A moving object can block the last leg without changing that ray.
    pub fn behind(&mut self, wall: Wall, ear: Vec3, sound: Vec3, flat: bool, moved: bool) {
        if let Some(search) = &mut self.search
            && search.wall.entity == wall.entity
            && search.wall.unit == wall.unit
            && ear.distance_to(search.ear) < 0.25 * f64::from(wall.unit)
            && sound.distance_to(search.sound) < 0.25 * f64::from(wall.unit)
        {
            if !moved {
                return;
            }
            // A clear upper bound or even the first two legs of a trial may
            // belong to the old geometry. Never publish a half-checked gap.
            if matches!(search.status, Status::Found | Status::Checking) {
                search.status = Status::Checking;
                search.leg = 0;
                return;
            }
        }
        self.search = Some(Search::new(wall, ear, sound, flat));
    }

    /// Only a finished search should give way to a more expensive finder.
    pub fn failed(&self) -> bool {
        self.search.as_ref().is_some_and(|search| search.status == Status::Failed)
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
            ends: [before, behind].map(|d| ear + ahead * f64::from(d)),
            side,
            aside: 0,
            above: if flat { ABOVE.len() } else { 0 },
            axis: Vec3::ZERO,
            low: 0.,
            high: 0.,
            clear: false,
            halves: 0,
            leg: 0,
            status: Status::Looking,
        };
        search.next();
        search
    }

    fn next(&mut self) {
        let aside = ASIDE.get(self.aside / 2).copied().unwrap_or(f64::INFINITY);
        let above = ABOVE.get(self.above).copied().unwrap_or(f64::INFINITY);
        if above < aside {
            self.axis = Vec3::UP;
            self.low = if self.above == 0 { 0. } else { ABOVE[self.above - 1] };
            self.high = above;
            self.above += 1;
        } else if aside.is_finite() {
            self.axis = if self.aside.is_multiple_of(2) { self.side } else { -self.side };
            self.low = if self.aside < 2 { 0. } else { ASIDE[self.aside / 2 - 1] };
            self.high = aside;
            self.aside += 1;
        } else {
            self.status = Status::Failed;
        }
    }

    fn points(&self, offset: f64) -> [Vec3; 2] {
        let aside = self.axis * (offset * f64::from(self.wall.unit));
        self.ends.map(|point| point + aside)
    }

    /// Test each leg separately. Only the ear and source may start inside
    /// something. In particular, a clear recess with a back wall is no gap.
    fn advance(&mut self, ask: &Rays, ear: Vec3, sound: Vec3) {
        while ask.remaining() > 0 && matches!(self.status, Status::Looking | Status::Checking) {
            let checking = self.status == Status::Checking;
            let offset = if self.clear && !checking { (self.low + self.high) * 0.5 } else { self.high };
            let [into, out] = self.points(offset);
            let (from, to) = match self.leg {
                0 => (ear, into),
                1 => (into, out),
                _ => (out, sound),
            };
            let Ok(hit) = ask.try_wall_between(from, to) else { break };
            let free = hit.is_none_or(|wall| match self.leg {
                0 => wall.near <= 0. && wall.far > 0.,
                2 => wall.far <= 0. && wall.near > 0.,
                _ => false,
            });
            if free && self.leg < 2 {
                self.leg += 1;
                continue;
            }
            self.leg = 0;
            if checking {
                if free {
                    self.status = Status::Found;
                } else {
                    *self = Self::new(self.wall, ear, sound, ask.flat);
                }
            } else if self.clear {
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
                self.clear = true;
            } else {
                self.next();
            }
        }
    }
}

impl Finder for Gaps {
    fn routes(&mut self, ask: &Rays, ear: Vec3, sound: Vec3, range: f32) -> Option<Route> {
        let search = self.search.as_mut()?;
        search.advance(ask, ear, sound);
        if search.status != Status::Found {
            return None;
        }
        let path = Route::through(ear, &search.points(search.high), sound, ask.metre, 1.)?;
        (path.length <= range).then_some(path)
    }
}

#[cfg(test)]
mod tests;
