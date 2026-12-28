//! Go by the map until there is enough ground for an exact path.
use super::{Cell, Layout, NavMesh, SIDES};
use crate::{Costs, NoPath, Path, Stop};
use agentengine_core::Vec3;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

impl Layout {
    /// A* over cells that share a side. Break ties by distance left, then coordinates.
    fn route(&self, start: Cell, goal: Cell, work: &mut u32) -> Option<Vec<Cell>> {
        if !self.cells.contains(&start) || !self.cells.contains(&goal) {
            return None;
        }
        let left = |[x, z]: Cell| x.abs_diff(goal[0]) + z.abs_diff(goal[1]);
        let mut queue = BinaryHeap::from([Reverse((left(start), left(start), start))]);
        let mut best = BTreeMap::from([(start, (0, start))]);
        while let Some(Reverse((total, rest, here))) = queue.pop() {
            *work = work.saturating_add(1);
            let steps = total - rest;
            if best[&here].0 != steps {
                continue;
            }
            if here == goal {
                let mut route = vec![goal];
                let mut at = goal;
                while at != start {
                    at = best[&at].1;
                    route.push(at);
                }
                route.reverse();
                return Some(route);
            }
            for (dx, dz) in SIDES {
                let next = [here[0] + dx, here[1] + dz];
                if !self.cells.contains(&next) || best.get(&next).is_some_and(|(cost, _)| *cost <= steps + 1) {
                    continue;
                }
                best.insert(next, (steps + 1, here));
                queue.push(Reverse((steps + 1 + left(next), left(next), next)));
            }
        }
        None
    }

    /// The middle of the edge between two cells, after rounding to whole tiles.
    fn border(&self, from: Cell, to: Cell, height: f32) -> Vec3 {
        let at = |i: usize| {
            let low = self.edge(from[i].max(to[i]));
            let high = self.edge(from[i].min(to[i]) + 1);
            (low + high) as f32 * 0.5 * self.plan.tile()
        };
        Vec3::new(at(0), height, at(1))
    }
}

impl NavMesh {
    /// The shortest sequence of adjacent map cells from start to goal, including both.
    /// Uses only the declared cells, even ones without ground yet. It knows no walls or
    /// links. `None` if there is no map, an end is outside it or the cells are disconnected.
    pub fn coarse_path(&self, from: Vec3, to: Vec3) -> Option<Vec<Cell>> {
        let map = &self.stream.as_ref()?.layout;
        if !from.is_finite() || !to.is_finite() {
            return None;
        }
        map.route(map.owner(self.tile_at(from, 0)), map.owner(self.tile_at(to, 0)), &mut 0)
    }

    pub(in crate::mesh) fn approach(
        &self,
        from: Vec3,
        to: Vec3,
        why: NoPath,
        costs: &Costs,
        work: &mut u32,
    ) -> Option<Path> {
        let stream = self.stream.as_ref()?;
        if !to.is_finite()
            || !from.is_finite()
            || why == NoPath::NoGoal && !self.missing(to)
            || why == NoPath::NoStart && !self.missing(from)
        {
            return None;
        }
        // At an edge the point itself can belong to the next cell. Start from the ground underfoot.
        let start = self.locate(from, self.within());
        let tile = start.map_or_else(|| self.tile_at(from, 0), |place| self.tiles[place.tile].at);
        let map = &stream.layout;
        let route = map.route(map.owner(tile), map.owner(self.tile_at(to, 0)), work)?;
        if start.is_none() {
            // Its own tile is away. Keep the goal until that tile arrives too.
            return Some(Path { stops: vec![Stop { at: from, link: None }] });
        }
        // Aim into a partial arrival, not back at its entry. An exact search on
        // the resident polygons decides how much of the way one can walk today.
        let target = if let Some(pair) = route.windows(2).find(|pair| !stream.live.contains_key(&pair[1])) {
            map.border(pair[0], pair[1], from.y)
        } else if route.iter().any(|cell| stream.live.get(cell).is_some_and(|(batch, n)| *n < batch.tile_count())) {
            to
        } else {
            return None;
        };
        self.search_near(from, target, costs, work)
    }
}
