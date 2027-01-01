//! Distances to all cells at once.
#[cfg(test)]
use super::Neighbours;
use super::search::{STEPS, STRAIGHT};
use super::{Grid, Layout, MAX_COST, middle};
use agentengine_core::{Vec2, Vec2i};

/// Set beside the step of a cell that somebody waits for.
const WANTED: u8 = 0x80;

/// The number of moves for each cell, and the step that led there. Both begin with zeros, which a system hands out
/// without touching them, so the far cells of a large map cost nothing.
#[derive(Clone, Debug, PartialEq)]
struct Field {
    layout: Layout,
    /// What it costs and one more. 0 where nobody gets.
    costs: Vec<u64>,
    /// How the search came here: a place in `STEPS` and one more.
    step: Vec<u8>,
}

impl Grid {
    /// Dijkstra. With `backwards` the walkers come from everywhere to `from`, which matters because a step
    /// costs what the cell that it enters costs. With `wanted` cells it looks towards them first and ends when all of
    /// them are known. Then only the ways from them are right.
    fn spread(&self, from: &[Vec2i], limit: f32, backwards: bool, wanted: Option<&[Vec2i]>, work: &mut u32) -> Field {
        let count = self.cells.len();
        let mut field = Field { layout: self.layout, costs: vec![0; count], step: vec![0; count] };
        // The root of 2 as somebody writes it has to be enough for a diagonal step.
        let limit = (f64::from(limit) * f64::from(STRAIGHT) + 0.01) as u64;
        let mut left = 0;
        let (mut low, mut high) = (Vec2i::splat(i32::MAX), Vec2i::splat(i32::MIN));
        for cell in wanted.into_iter().flatten().filter(|cell| self.is_free(**cell)) {
            let step = &mut field.step[self.index(*cell)];
            left += usize::from(*step == 0);
            *step = WANTED;
            (low, high) = (low.min(*cell), high.max(*cell));
        }
        let nobody = low.x > high.x;
        // What is left at least to the nearest of them.
        let ahead = |cell: Vec2i| if nobody { 0 } else { self.left(cell, cell.clamp(low, high)) };
        // All open ways differ by less than the longest step there and back, so one list for each cost is enough.
        let dearest = if self.is_plain() { 1 } else { usize::from(MAX_COST) };
        let mut lists = vec![Vec::new(); self.step_cost(STEPS.len() - 1) as usize * dearest * 2 + 1];
        let ring = lists.len();
        let (mut now, mut open) = (u64::MAX, 0);
        for cell in from.iter().filter(|cell| self.is_free(**cell)) {
            field.costs[self.index(*cell)] = 1;
            now = now.min(ahead(*cell));
            lists[ahead(*cell) as usize % ring].push(self.index(*cell) as u32);
            open += 1;
        }
        let width = self.layout.size.x as isize;
        let steps: Vec<(isize, u64)> = STEPS[..self.step_count()]
            .iter()
            .enumerate()
            .map(|(number, step)| (step.y as isize * width + step.x as isize, u64::from(self.step_cost(number))))
            .collect();
        while open > 0 && (wanted.is_none() || left > 0) && now <= limit {
            let mut list = std::mem::take(&mut lists[now as usize % ring]);
            open -= list.len();
            for index in list.drain(..) {
                let (place, cell) = (index as usize, self.at(index));
                let cost = field.costs[place] - 1;
                // It can be in two lists if a shorter way was found later.
                if cost + ahead(cell) != now {
                    continue;
                }
                if field.step[place] & WANTED != 0 {
                    field.step[place] &= !WANTED;
                    left -= 1;
                }
                *work += 1;
                let free = self.rows.free_around(cell.x, cell.y);
                for (number, (way, long)) in steps.iter().enumerate() {
                    if free >> number & 1 == 0 {
                        continue;
                    }
                    let next = (place as isize + way) as usize;
                    let reached = cost + long * u64::from(self.cells[if backwards { place } else { next }]);
                    let old = field.costs[next];
                    if old == 0 || reached + 1 < old {
                        let total = reached + ahead(cell + STEPS[number]);
                        if total <= limit {
                            field.costs[next] = reached + 1;
                            field.step[next] = field.step[next] & WANTED | (number as u8 + 1);
                            lists[total as usize % ring].push(next as u32);
                            open += 1;
                        }
                    }
                }
            }
            // Towards the wanted cells a step can cost nothing more, so there can be new ones with the same total.
            if lists[now as usize % ring].is_empty() {
                lists[now as usize % ring] = list;
                now += 1;
            }
        }
        field
    }

    /// Where a unit can go with so many moves, and how many it needs. `f32::INFINITY` looks at all cells.
    ///
    /// ```
    /// # use agentengine_nav::*;
    /// # use agentengine_core::Vec2i;
    /// let grid = Grid::new(20, 20).with_neighbours(Neighbours::Four);
    /// let range = grid.distances(Vec2i::new(10, 10), 5.);
    /// assert_eq!(range.moves(Vec2i::new(13, 12)), Some(5.));
    /// assert_eq!(range.moves(Vec2i::new(13, 13)), None);
    /// assert_eq!(range.cells().count(), 61);
    /// ```
    pub fn distances(&self, from: Vec2i, limit: f32) -> Distances {
        self.distances_from(&[from], limit)
    }
    /// From the nearest of several cells, for example to find the nearest shop.
    pub fn distances_from(&self, from: &[Vec2i], limit: f32) -> Distances {
        Distances(self.spread(from, limit, false, None, &mut 0))
    }
    /// The way to the nearest of these cells, from everywhere. One of these is cheaper than a path for each
    /// walker as soon as there are a few dozen. [`navigate`](crate::navigate) uses it by itself.
    pub fn flow(&self, goals: &[Vec2i]) -> FlowField {
        FlowField(self.spread(goals, f32::INFINITY, true, None, &mut 0))
    }
    /// A flow that is only known on the ways from some cells.
    pub(crate) fn flow_for(&self, goal: Vec2i, walkers: &[Vec2i], work: &mut u32) -> FlowField {
        FlowField(self.spread(&[goal], f32::INFINITY, true, Some(walkers), work))
    }
}

impl Field {
    fn moves(&self, cell: Vec2i) -> Option<f32> {
        let cost = if self.layout.contains(cell) { self.costs[self.layout.index(cell)] } else { 0 };
        (cost > 0).then(|| (cost - 1) as f32 / STRAIGHT as f32)
    }
    /// The cell from which the search came here.
    fn before(&self, cell: Vec2i) -> Option<Vec2i> {
        let step = if self.layout.contains(cell) { self.step[self.layout.index(cell)] & !WANTED } else { 0 };
        (step > 0).then(|| cell - STEPS[usize::from(step) - 1])
    }
    fn chain(&self, cell: Vec2i) -> Vec<Vec2i> {
        let first = self.moves(cell).map(|_| cell);
        std::iter::successors(first, |cell| self.before(*cell)).collect()
    }
}

/// Where a unit can go: see [`Grid::distances`].
#[derive(Clone, Debug, PartialEq)]
pub struct Distances(Field);

impl Distances {
    /// `None` if the cell is too far away.
    pub fn moves(&self, cell: Vec2i) -> Option<f32> {
        self.0.moves(cell)
    }
    /// All cells in range with their moves.
    pub fn cells(&self) -> impl Iterator<Item = (Vec2i, f32)> + '_ {
        self.0.layout.cells().filter_map(|cell| Some((cell, self.moves(cell)?)))
    }
    /// The way to a cell in range, both ends included. Empty if it is too far away.
    pub fn path(&self, to: Vec2i) -> Vec<Vec2i> {
        let mut path = self.0.chain(to);
        path.reverse();
        path
    }
}

/// The way to a goal from every cell: see [`Grid::flow`].
#[derive(Clone, Debug, PartialEq)]
pub struct FlowField(Field);

impl FlowField {
    /// How far the goal is. `None` where no way leads to it.
    pub fn moves(&self, cell: Vec2i) -> Option<f32> {
        self.0.moves(cell)
    }
    /// The next cell on the way, or `None` at the goal and where no way leads to it.
    pub fn next(&self, cell: Vec2i) -> Option<Vec2i> {
        self.0.before(cell)
    }
    /// Where a walker at this point should go: a vector of length 1, or zero. It leads through the middle of
    /// the next cell, so a walker beside the way comes back to it.
    pub fn direction(&self, point: Vec2) -> Vec2 {
        let at = self.0.layout.inward(point);
        let next = self.next(Vec2i::new(at.x.floor() as i32, at.y.floor() as i32));
        next.map_or(Vec2::ZERO, |next| (middle(next) - at).normalized())
    }
    /// All cells from here to the goal. Empty where no way leads to it.
    pub fn path(&self, from: Vec2i) -> Vec<Vec2i> {
        self.0.chain(from)
    }
}

#[test]
fn a_flow_for_some_is_right_for_them_and_looks_at_less() {
    let mut random = agentengine_world::Random::new(8);
    for round in 0..300 {
        let (width, height) = (random.whole(3, 90) as i32, random.whole(3, 90) as i32);
        let kind = [Neighbours::Four, Neighbours::Eight, Neighbours::EightEqual][round % 3];
        let mut grid = Grid::new(width, height).with_neighbours(kind);
        for cell in grid.cells().collect::<Vec<_>>() {
            let cost = if round % 2 == 0 { 1 } else { random.whole(1, 9) as u8 };
            grid.set_cost(cell, if random.chance(0.25) { 0 } else { cost });
        }
        let mut cell =
            || Vec2i::new(random.whole(0, width as i64 - 1) as i32, random.whole(0, height as i64 - 1) as i32);
        let (goal, near) = (cell(), cell());
        let starts: Vec<_> = (0..12).map(|i| (near + Vec2i::new(i % 4, i / 4)).min(grid.size() - Vec2i::ONE)).collect();
        let (all, mut work) = (grid.flow(&[goal]), 0);
        let some = grid.flow_for(goal, &starts, &mut work);
        assert!(work as usize <= grid.cells.len());
        for start in starts.iter().filter(|start| all.moves(**start).is_some()) {
            assert_eq!(some.moves(*start), all.moves(*start), "round {round}, {start:?} to {goal:?}");
            let (path, mut moves) = (some.path(*start), 0);
            for step in path.windows(2) {
                let way = STEPS.iter().position(|way| *way == step[1] - step[0]).unwrap();
                assert!(grid.can_step(step[0], STEPS[way]));
                moves += grid.step_cost(way) * u32::from(grid.cells[grid.index(step[1])]);
            }
            assert_eq!((path[path.len() - 1], Some(moves as f32 / STRAIGHT as f32)), (goal, some.moves(*start)));
        }
        assert!(grid.flow_for(goal, &[], &mut 0).path(near).len() <= 1);
    }
}
