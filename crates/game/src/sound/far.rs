//! A walking path suggests the turns around distant walls. Only the physics of
//! this picture can say whether the sound fits through them.
use super::rays::{Exhausted, Rays};
use super::ways::{BENDS, Route};
use agentengine_core::{Aabb, Vec3};
use agentengine_nav::NavMesh;
use agentengine_reflect::{Kind, Reflect, state_hash};

/// Searches of the mesh in one picture, for all voices together.
const SEARCHES: u8 = 2;
/// How many places one search looks at. Afterwards the wall has to do.
const STEPS: u32 = 1000;
/// How often one search looks for the ground along its path.
const LOOKS: f64 = 200.;

/// Look for the mesh in the fields of the game, down to `level.navigation.mesh`.
/// Lists can be long, and a world or the physics holds none.
fn find(item: &dyn Reflect, deep: u8, found: &mut dyn FnMut(&NavMesh)) {
    if let Some(any) = item.as_any() {
        if let Some(mesh) = any.downcast_ref() {
            found(mesh);
        }
    } else if deep > 0 && item.part_kind() == Kind::Object {
        item.each_part(&mut |part| find(part.item, deep - 1, found));
    }
}

/// Borrow the mesh of the game just for the question.
fn with_mesh<T>(ask: &Rays, question: impl FnOnce(&NavMesh) -> T) -> Option<T> {
    if !ask.physics || ask.flat {
        return None;
    }
    let mut question = Some(question);
    let mut answer = None;
    find(ask.around.game?, 3, &mut |mesh| {
        if let Some(question) = question.take() {
            answer = Some(question(mesh));
        }
    });
    answer
}

/// Another mesh can have the same version on different ground.
#[derive(Clone, Copy, PartialEq)]
struct Ground {
    version: u64,
    hash: u64,
    metre: f32,
}

fn ground(ask: &Rays) -> Option<Ground> {
    with_mesh(ask, |mesh| Ground { version: mesh.version(), hash: state_hash(mesh), metre: ask.metre })
}

/// What one picture asked of the mesh.
#[derive(Default)]
pub struct Mesh {
    pub(super) searches: u8,
    /// Remember a missing mesh too. A new one must refresh a preview.
    ground: Option<Option<Ground>>,
}

impl Mesh {
    pub fn fresh(&self, ask: &Rays) -> bool {
        self.ground.is_none_or(|old| old == ground(ask))
    }

    /// Search again once an end has moved a metre from where it was at the
    /// last search, or four if that has found nothing. Until this voice has
    /// its turn, the old way will do, as its legs are checked in any case.
    pub fn route(&mut self, ask: &Rays, trail: &mut Trail, ear: Vec3, sound: Vec3, range: f32) -> Option<Route> {
        let ground = (*self.ground.get_or_insert_with(|| ground(ask)))?;
        let ends = [ear, sound];
        let known = trail.search.as_ref().is_some_and(|old| {
            let least = if old.status == Status::Blocked { 4. } else { 1. };
            old.ground == ground && !moved(old.origin, ends, least * ask.metre)
        });
        if !known && self.searches < SEARCHES && ask.remaining() > 0 {
            self.searches += 1;
            let points = with_mesh(ask, |mesh| turns(mesh, ear, sound, range, ask.metre)).flatten().unwrap_or_default();
            let last = trail.search.replace(Box::new(Search::new(ground, ends, points)));
            trail.proven = last
                .filter(|last| last.status == Status::Clear)
                .or(trail.proven.take())
                .filter(|last| last.ground == ground);
        }
        trail.route(ask, ends).filter(|way| way.length <= range)
    }

    /// Whether the mesh has yet to say if there is a way. Ask after `route`.
    pub fn waits(&self, trail: &Trail) -> bool {
        self.ground.flatten().is_some_and(|ground| {
            trail.proven.is_none()
                && trail.search.as_ref().is_none_or(|last| last.ground != ground || last.status == Status::Looking)
        })
    }
}

fn moved(from: [Vec3; 2], to: [Vec3; 2], least: f32) -> bool {
    from.iter().zip(to).any(|(a, b)| a.distance_to(b) >= f64::from(least))
}

/// The corners of the walking path, as high above it as the ear is above its
/// own ground. Stay within the room that a walker needs, so that a camera
/// above the head still fits through a door. Nothing for a path that is
/// longer than the range in metres.
fn turns(mesh: &NavMesh, ear: Vec3, sound: Vec3, range: f32, metre: f32) -> Option<Vec<Vec3>> {
    let unit = f64::from(metre);
    // From a little below, so that no floor above is nearer.
    let below = |at: Vec3| mesh.nearest_within(at - Vec3::UP * unit, 5. * metre);
    let from = below(ear)?;
    let path = mesh.shortest(from, below(sound)?, range * metre, STEPS)?;
    let body = mesh.settings();
    let lift = (ear.y - from.y).clamp(body.height * 0.5, body.height * 0.9);
    let stride = (path.length() / LOOKS).max(unit);
    let mut line: Vec<Vec3> = Vec::new();
    for at in path.points() {
        // A path has no corner at the foot or the top of a ramp.
        if let Some(&start) = line.last() {
            let mut hill = vec![start];
            let steps = (start.distance_to(at) / stride) as usize;
            for step in 1..steps {
                let y = hill[step - 1].y;
                let on = Vec3 { y, ..start.lerp(at, step as f64 / steps as f64) };
                hill.push(mesh.nearest_within(on, 1.5 * metre).unwrap_or(on));
            }
            hill.push(at);
            fold(&hill, body.step, &mut line);
        }
        line.push(at);
    }
    line.iter_mut().for_each(|at| at.y += lift);
    // What is next to an end is no turn.
    line.retain(|at| [ear, sound].iter().all(|end| at.distance_to(*end) >= unit));
    Some(line)
}

/// Keep the points where the ground leaves the straight line between the two
/// ends by more than a step.
fn fold(hill: &[Vec3], step: f32, line: &mut Vec<Vec3>) {
    let last = hill.len() - 1;
    let off = |i: usize| (hill[i].y - hill[0].lerp(hill[last], i as f64 / last as f64).y).abs();
    if let Some(i) = (1..last).max_by(|&a, &b| off(a).total_cmp(&off(b)))
        && off(i) > step
    {
        fold(&hill[..=i], step, line);
        line.push(hill[i]);
        fold(&hill[i..], step, line);
    }
}

/// What one voice knows about its way. Empty unless the source is hidden and
/// the other finders have failed.
#[derive(Default)]
pub struct Trail {
    search: Option<Box<Search>>,
    /// The way before that search, until the new one is known to be clear.
    proven: Option<Box<Search>>,
}

impl Trail {
    /// Whether a way is known, and only its two ends have to be checked.
    pub fn is_open(&self) -> bool {
        self.proven.is_some() || self.search.as_ref().is_some_and(|search| search.status == Status::Clear)
    }

    /// Without a point there is no leg that a wall could open.
    pub fn area(&self) -> Option<Aabb> {
        let all = self.proven.iter().chain(&self.search).filter(|search| !search.points.is_empty());
        all.map(|search| search.area).reduce(Aabb::merge)
    }

    fn route(&mut self, ask: &Rays, ends: [Vec3; 2]) -> Option<Route> {
        let old = self.proven.as_mut().and_then(|old| old.route(ask, ends).ok()?);
        let new = self.search.as_mut()?;
        let way = new.route(ask, ends).ok().flatten();
        if way.is_some() || self.proven.as_ref().is_some_and(|old| old.status != Status::Clear) {
            self.proven = None;
        } else if new.status == Status::Blocked
            && let Some(mut old) = self.proven.take()
        {
            // It is the only one. Ask the mesh again after the next metre.
            old.origin = new.origin;
            self.search = Some(old);
        }
        way.or(old)
    }

    /// Only a wall on one of the checked legs makes a difference. A closed
    /// door can be there without a change of the mesh.
    pub fn invalidate(&mut self, changes: &[Aabb]) {
        if self.proven.as_ref().is_some_and(|old| old.touched(changes)) {
            self.proven = None;
        }
        if let Some(search) = &mut self.search
            && search.touched(changes)
        {
            search.restart(search.ends);
        }
    }
}

#[derive(PartialEq)]
enum Status {
    Looking,
    Clear,
    Blocked,
}

/// Go from turn to turn and leave out those that nothing needs. A search
/// stopped by the ray allowance goes on in the next picture.
struct Search {
    ground: Ground,
    /// Where the ends were when the mesh was asked.
    origin: [Vec3; 2],
    /// All that the legs can touch.
    area: Aabb,
    points: Vec<Vec3>,
    /// The ends of the checked legs.
    ends: [Vec3; 2],
    bends: Vec<Vec3>,
    /// The first point after the last bend, and the next one to check.
    first: usize,
    next: usize,
    /// Whether the point before `next` is in sight.
    seen: bool,
    status: Status,
}

impl Search {
    fn new(ground: Ground, ends: [Vec3; 2], points: Vec<Vec3>) -> Self {
        let line = Aabb::new(ends[0], Vec3::ZERO).expand(ends[1]);
        let area = points.iter().fold(line, |area, at| area.expand(*at)).grow(f64::from(ground.metre));
        let bends = Vec::new();
        let status = Status::Blocked;
        let mut search =
            Self { ground, origin: ends, area, points, ends, bends, first: 0, next: 0, seen: false, status };
        search.restart(ends);
        search
    }

    fn restart(&mut self, ends: [Vec3; 2]) {
        self.ends = ends;
        self.bends.clear();
        (self.first, self.next, self.seen) = (0, 0, false);
        // The straight line is known to be blocked.
        self.status = if self.points.is_empty() { Status::Blocked } else { Status::Looking };
    }

    fn touched(&self, changes: &[Aabb]) -> bool {
        let hit = |a: Vec3, b: Vec3| changes.iter().any(|wall| wall.intersects_segment(a, b).is_some());
        let mut from = self.ends[0];
        for &bend in &self.bends {
            if hit(from, bend) {
                return true;
            }
            from = bend;
        }
        // Without a way, each leg from here may have failed.
        let open = if self.status == Status::Clear { &[] } else { &self.points[self.first..] };
        hit(from, self.ends[1]) || open.iter().any(|&at| hit(from, at))
    }

    fn route(&mut self, ask: &Rays, ends: [Vec3; 2]) -> Result<Option<Route>, Exhausted> {
        let clear = |a: Vec3, b: Vec3| Ok(a == b || ask.try_wall_between(a, b)?.is_none());
        let [ear, sound] = ends;
        if self.status == Status::Blocked {
            if !moved(self.ends, ends, 0.25 * ask.metre) {
                return Ok(None);
            }
            self.restart(ends);
        }
        // After a small move the legs between the turns are still good.
        if self.ends[0] != ear {
            match self.bends.first() {
                Some(&bend) if clear(ear, bend)? => self.ends[0] = ear,
                _ => self.restart(ends),
            }
        }
        if self.ends[1] != sound {
            if self.status == Status::Clear && !clear(self.bends.last().copied().unwrap_or(ear), sound)? {
                self.restart(ends);
            }
            self.ends[1] = sound;
        }
        while self.status == Status::Looking {
            let from = self.bends.last().copied().unwrap_or(ear);
            let last = self.next == self.points.len();
            if clear(from, if last { sound } else { self.points[self.next] })? {
                self.seen = true;
                if last {
                    self.status = Status::Clear;
                } else {
                    self.next += 1;
                }
            } else if self.seen && self.bends.len() < BENDS {
                self.bends.push(self.points[self.next - 1]);
                self.first = self.next;
                self.seen = false;
            } else if self.seen || last {
                self.status = Status::Blocked;
            } else {
                self.next += 1;
            }
        }
        if self.status == Status::Blocked {
            return Ok(None);
        }
        Ok(Route::through(ear, &self.bends, sound, ask.metre, 1.))
    }
}

#[cfg(all(test, feature = "physics"))]
pub(super) mod tests;
