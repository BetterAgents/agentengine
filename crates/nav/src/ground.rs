//! What grids and meshes have in common for walkers.
use crate::{Grid, Link};
use agentengine_core::{Fault, Vec2, Vec2i, Vec3, jobs};
use agentengine_reflect::Reflect;
use std::collections::BTreeMap;
use std::fmt;

/// The place on the map of a point in space, seen from above with -Z at the top.
///
/// A grid is flat, with X to the right and Y up. Lying on the ground its Y goes forward, to -Z.
pub fn flat(point: Vec3) -> Vec2 {
    Vec2::new(point.x, -point.z)
}
/// The opposite of [`flat`].
pub fn ground(point: Vec2, height: f32) -> Vec3 {
    Vec3::new(point.x, height, -point.y)
}

/// Why there is no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum NoPath {
    /// There is nothing to walk on near the start.
    NoStart,
    /// There is nothing to walk on near the goal.
    NoGoal,
    /// One can walk at both ends, but nothing connects them.
    Islands,
    /// They are connected, but not for somebody of this width.
    TooNarrow,
    /// The only ways lead through areas or links that this walker must not use.
    Forbidden,
    /// The way over the map needs ground that has not arrived yet.
    Unloaded,
}

impl fmt::Display for NoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoStart => "there is nothing to walk on near the start",
            Self::NoGoal => "there is nothing to walk on near the goal",
            Self::Islands => "start and goal are on two islands that nothing connects",
            Self::TooNarrow => "the only ways between start and goal are too narrow",
            Self::Unloaded => "some ground on the way is not loaded yet",
            Self::Forbidden => "the only ways between start and goal lead through what this walker must not use",
        })
    }
}

impl NoPath {
    /// What to do about it.
    pub fn fix(self) -> &'static str {
        match self {
            Self::NoStart => "move the start onto the ground, or look at the overlay for a hole in it",
            Self::NoGoal => {
                "choose a goal on the ground, for example with `nearest`, or ask a mesh for `path_near`, which leads as \
                 close to it as one can get"
            }
            Self::Islands => "add a link between them, remove what blocks the way, or choose another goal",
            Self::TooNarrow => "make the way wider, or the radius of the mesh or grid smaller",
            Self::Unloaded => "install the next tiles on the way to the goal",
            Self::Forbidden => "take the infinite cost out of the `costs` of the walker, or open another way",
        }
    }
}

impl From<NoPath> for Fault {
    fn from(why: NoPath) -> Self {
        Fault::new(why.to_string()).fix(why.fix())
    }
}

/// What areas and links cost for one kind of walker, by the name of the area, instead of what they cost for all.
/// `f32::INFINITY`, in files `"inf"`, forbids it.
pub type Costs = BTreeMap<String, f32>;

/// A place where a path turns.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Stop {
    pub at: Vec3,
    /// The name of the link that leads from here to the next stop.
    #[reflect(default)]
    pub link: Option<String>,
}

/// A way for a walker: straight from stop to stop.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Path {
    /// The first is the start and the last is the goal, each moved to the nearest place where one can walk.
    pub stops: Vec<Stop>,
}

impl Path {
    pub fn length(&self) -> f64 {
        self.stops.windows(2).map(|leg| leg[0].at.distance_to(leg[1].at)).sum()
    }
    pub fn points(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.stops.iter().map(|stop| stop.at)
    }
}

/// Something to walk on: a [`Grid`] or a [`NavMesh`](crate::NavMesh). All points are in space, also those of
/// a grid: see [`ground`].
pub trait Ground: Sync {
    /// Changes whenever a path may no longer be right.
    fn version(&self) -> u64;
    /// The radius of the walkers that it is made for.
    fn radius(&self) -> f32;
    /// Whether it knows no heights, so that the height of a walker is left to the game.
    fn is_flat(&self) -> bool {
        false
    }
    /// Whether ground can come and go in cells. Discard stale paths even while waiting for a search.
    fn is_streamed(&self) -> bool {
        false
    }
    /// After a failed search, the part of the way one can walk until the next cells arrive.
    fn frontier(&self, _from: Vec3, _to: Vec3, _why: NoPath, _costs: &Costs, _work: &mut u32) -> Option<Path> {
        None
    }
    /// The nearest place where one can walk. `None` if it is farther than a step or two away.
    fn nearest(&self, point: Vec3) -> Option<Vec3>;
    /// The way between two points. Adds the number of places that the search looked at to `work`.
    fn find_path(&self, from: Vec3, to: Vec3, radius: f32, costs: &Costs, work: &mut u32) -> Result<Path, NoPath>;
    /// How many of so many walkers to one goal [`find_paths`](Self::find_paths) should get at once, because it finds
    /// their ways with less work than one by one. Walkers that are near each other come together. Each such part is a
    /// search of its own, and several can run at the same time.
    fn shares(&self, _walkers: usize) -> usize {
        1
    }
    /// Ways to one goal from many places, each with the radius of a walker. They are as good as those of
    /// [`find_path`](Self::find_path). Beside each stands how many places the search has looked at since the one before.
    /// There can be fewer ways than places, but at least one: it stops when it has looked at `most`, and may stop after a
    /// long search without a way. Ways that only come together cost 0 but for the first.
    fn find_paths(&self, from: &[(Vec3, f32)], to: Vec3, costs: &Costs, most: u32) -> Vec<(Result<Path, NoPath>, u32)> {
        one_by_one(from, most, |from, radius, work| self.find_path(from, to, radius, costs, work))
    }
    /// The way to the place nearest to `to` that one can get to, for when [`find_path`](Self::find_path) finds none.
    /// `None` if there is nothing to walk on near the start.
    fn find_nearest(&self, _from: Vec3, _to: Vec3, _radius: f32, _costs: &Costs, _work: &mut u32) -> Option<Path> {
        None
    }
    /// Whether one can walk between two points in a straight line.
    fn is_clear(&self, from: Vec3, to: Vec3, radius: f32) -> bool;
    /// How far one gets in a straight line: the end, or the last place before something that is in the way.
    fn walk_to(&self, from: Vec3, to: Vec3, radius: f32) -> Vec3 {
        if self.is_clear(from, to, radius) {
            return to;
        }
        let (mut free, mut blocked) = (0., 1.);
        for _ in 0..6 {
            let middle = (free + blocked) / 2.;
            if self.is_clear(from, from.lerp(to, middle), radius) { free = middle } else { blocked = middle }
        }
        from.lerp(to, free)
    }
    /// What it costs to walk in a straight line, in metres of ordinary ground. `None` if something is in the way.
    fn straight(&self, from: Vec3, to: Vec3, radius: f32, costs: &Costs) -> Option<f64>;
    /// What there is to know about a link on a path.
    fn link(&self, _name: &str) -> Option<&Link> {
        None
    }
    /// Go from a point on the ground towards another, along walls where they are in the way.
    fn slide(&self, from: Vec3, to: Vec3, radius: f32) -> Vec3;
    /// Walls beside a point: the direction away from each, of length 1 and flat, and how much room is left. Corners
    /// that one can go around do not count.
    fn walls(&self, point: Vec3, radius: f32, within: f32, visit: &mut dyn FnMut(Vec2, f32));
}

/// A search that finds no way after so many places has looked everywhere.
const IN_VAIN: u32 = 32;

/// Find a way from each place until `most` is reached, or until one has searched in vain. Then the others most likely do
/// too, and the walker may want to look for the nearest place first.
pub(crate) fn one_by_one(
    from: &[(Vec3, f32)],
    most: u32,
    mut find: impl FnMut(Vec3, f32, &mut u32) -> Result<Path, NoPath>,
) -> Vec<(Result<Path, NoPath>, u32)> {
    let (mut paths, mut all) = (Vec::with_capacity(from.len()), 0u32);
    for (from, radius) in from {
        let mut work = 0;
        let path = find(*from, *radius, &mut work);
        // Never nothing, which would say that it came with the one before.
        work = work.max(1);
        let in_vain = path.is_err() && work >= IN_VAIN;
        paths.push((path, work));
        all = all.saturating_add(work);
        if all >= most || in_vain {
            break;
        }
    }
    paths
}

/// How far from a wrong point the right one is looked for, in cells or in radii of the widest walker if that is more.
const SEARCH: f32 = 2.5;

impl Grid {
    /// The width of a walker in cells, as far as the grid knows about it.
    fn width(&self, radius: f32) -> f32 {
        radius.min(self.radius()) / self.cell_size()
    }
    fn search(&self) -> f32 {
        SEARCH * (self.radius() * 2. / self.cell_size()).max(1.)
    }
    fn in_cells(&self, point: Vec3) -> Vec2 {
        (flat(point) - self.origin()) / f64::from(self.cell_size())
    }
    /// What a line between two points in cells costs, in the unit of the map.
    fn price(&self, from: Vec2, to: Vec2) -> f64 {
        let length = if self.is_plain() { from.distance_to(to) } else { self.line_cost(from, to) };
        length * f64::from(self.cell_size())
    }
    fn in_space(&self, point: Vec2, height: f32) -> Vec3 {
        ground(self.origin() + point * f64::from(self.cell_size()), height)
    }
    /// Cells to a path, with the exact ends in place of the middle of the first and the last cell.
    fn stops(&self, cells: &[Vec2i], from: Vec3, to: Vec3, radius: f32) -> Path {
        let width = self.width(radius);
        let mut points: Vec<Vec2> = cells.iter().map(|c| Vec2::new(c.x as f32 + 0.5, c.y as f32 + 0.5)).collect();
        // An end that is not in its cell was blocked, and the nearest cell is all there is.
        let exact = |end: Vec3, cell: Vec2| {
            let end = self.in_cells(end);
            let fits = self.fit(end, width);
            if end.floor() == cell.floor() && fits.floor() == cell.floor() { fits } else { cell }
        };
        let last = points.len() - 1;
        let (first, end) = (exact(from, points[0]), exact(to, points[last]));
        if last == 0 {
            points = vec![first, end];
        } else {
            // From beside the middle of a cell the next one may be behind a corner.
            if self.clear(first, points[1], width) {
                points[0] = first
            } else {
                points.insert(0, first)
            }
            let last = points.len() - 1;
            if self.clear(points[last - 1], end, width) { points[last] = end } else { points.push(end) }
        }
        let kept = self.tighten(&points, width);
        let stop = |i: usize| Stop { at: self.in_space(points[i], from.y), link: None };
        Path { stops: kept.into_iter().map(stop).collect() }
    }
}

impl Ground for Grid {
    fn version(&self) -> u64 {
        self.version()
    }
    fn radius(&self) -> f32 {
        self.radius()
    }
    fn is_flat(&self) -> bool {
        true
    }
    fn nearest(&self, point: Vec3) -> Option<Vec3> {
        let at = self.in_cells(point);
        let cell = self.nearest_free(at, self.search())?;
        let low = Vec2::from(cell);
        let inside = self.fit(at.clamp(low, low + Vec2::ONE), self.width(self.radius()));
        Some(self.in_space(inside, point.y))
    }
    fn find_path(&self, from: Vec3, to: Vec3, radius: f32, _: &Costs, work: &mut u32) -> Result<Path, NoPath> {
        let start = self.nearest_free(self.in_cells(from), self.search()).ok_or(NoPath::NoStart)?;
        let goal = self.nearest_free(self.in_cells(to), self.search()).ok_or(NoPath::NoGoal)?;
        Ok(self.stops(&self.counted_path(start, goal, work)?, from, to, radius))
    }
    fn shares(&self, walkers: usize) -> usize {
        if walkers < 8 { 1 } else { walkers.min(250) }
    }
    fn find_paths(&self, from: &[(Vec3, f32)], to: Vec3, costs: &Costs, most: u32) -> Vec<(Result<Path, NoPath>, u32)> {
        let alone = || one_by_one(from, most, |from, radius, work| self.find_path(from, to, radius, costs, work));
        let goal = self.nearest_free(self.in_cells(to), self.search());
        let (Some(goal), true) = (goal, self.shares(from.len()) > 1) else { return alone() };
        let starts: Vec<_> = from
            .iter()
            .map(|(from, _)| {
                let start = self.nearest_free(self.in_cells(*from), self.search()).ok_or(NoPath::NoStart)?;
                self.check(start, goal).map(|()| start)
            })
            .collect();
        let known: Vec<_> = starts.iter().filter_map(|start| start.ok()).collect();
        // One search from the goal finds all of them, but for a few who are far apart it would look at half the map.
        let (low, high) = known.iter().fold((goal, goal), |(low, high), cell| (low.min(*cell), high.max(*cell)));
        let size = high - low + Vec2i::ONE;
        if size.x as usize * size.y as usize > known.len() * 2000 && !known.is_empty() {
            return alone();
        }
        let mut cells = 0;
        let flow = self.flow_for(goal, &known, &mut cells);
        let path = |(start, (from, radius)): &(Result<_, NoPath>, &(Vec3, f32))| {
            let way = start.map(|start| flow.path(start));
            (way.as_ref().map_or(0, |way| way.len() as u32), way.map(|way| self.stops(&way, *from, to, *radius)))
        };
        // Most of the time goes into following the ways and pulling them tight.
        let starts: Vec<_> = starts.into_iter().zip(from).collect();
        let found = if jobs::threads() > 1 { jobs::map(&starts, path) } else { starts.iter().map(path).collect() };
        // The first one pays for all. A way needs half the time of as many cells, and threads can share them.
        cells += found.iter().map(|(way, _)| way).sum::<u32>() / 2;
        let work = |i: usize| if i == 0 { cells } else { 0 };
        found.into_iter().enumerate().map(|(i, (_, path))| (path, work(i))).collect()
    }
    fn find_nearest(&self, from: Vec3, to: Vec3, radius: f32, _: &Costs, work: &mut u32) -> Option<Path> {
        let start = self.nearest_free(self.in_cells(from), self.search())?;
        let goal = self.in_cells(to);
        let cell = self.nearest_from(start, goal, work);
        let low = Vec2::from(cell);
        let end = self.fit(goal.clamp(low, low + Vec2::ONE), self.width(radius));
        let cells = self.counted_path(start, cell, work).ok()?;
        Some(self.stops(&cells, from, self.in_space(end, from.y), radius))
    }
    fn is_clear(&self, from: Vec3, to: Vec3, radius: f32) -> bool {
        self.clear(self.in_cells(from), self.in_cells(to), self.width(radius))
    }
    fn straight(&self, from: Vec3, to: Vec3, radius: f32, _: &Costs) -> Option<f64> {
        self.is_clear(from, to, radius).then(|| self.price(self.in_cells(from), self.in_cells(to)))
    }
    fn slide(&self, from: Vec3, to: Vec3, radius: f32) -> Vec3 {
        let at = Grid::slide(self, self.in_cells(from), self.in_cells(to), self.width(radius));
        self.in_space(at, from.y)
    }
    fn walls(&self, point: Vec3, radius: f32, within: f32, visit: &mut dyn FnMut(Vec2, f32)) {
        let (at, width) = (self.in_cells(point), self.width(radius));
        Grid::walls(self, at, width + within / self.cell_size(), &mut |nearest, far| {
            if far > 0. && (nearest.x == at.x || nearest.y == at.y) {
                visit((at - nearest).normalized(), (far - width) * self.cell_size());
            }
        });
    }
}
