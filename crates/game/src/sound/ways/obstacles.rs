//! Which of the last picture's answers can still be used. Use the positions
//! seen by physics, including parent changes that touch no component column.
use super::Rays;
use agentengine_core::Aabb;
use agentengine_world::Entity;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Obstacles {
    area: Option<Aabb>,
    walls: HashMap<(usize, Entity), Wall>,
}

struct Wall {
    key: u64,
    bounds: Aabb,
    seen: bool,
}

impl Obstacles {
    /// A headless answer can outlive an edit in the same tick.
    pub fn matches(&self, ask: &Rays) -> bool {
        let Some(area) = self.area else { return true };
        let mut same = true;
        let mut count = 0;
        ask.walls_in(area, |id, key, bounds| {
            same &= self.walls.get(&id).is_some_and(|old| old.key == key && old.bounds == bounds);
            count += 1;
        });
        same && count == self.walls.len()
    }

    /// The broad phase visits only the part of the scene the searches can
    /// reach. Both the old and new bounds count, including a wall that enters
    /// or leaves the box, disappears or changes shape without changing size.
    pub fn changes(&mut self, ask: &Rays, area: Aabb) -> Vec<Aabb> {
        let first = self.area.replace(area).is_none();
        let mut changed: Vec<Aabb> = Vec::new();
        let mut add = |bounds: Aabb| {
            // Include contact with a face, also in the flat plane at z = 0.
            let bounds = bounds.grow(0.001 * f64::from(ask.metre));
            // Bound the number of comparisons per saved leg in a busy scene.
            if changed.len() < 64 {
                changed.push(bounds);
            } else {
                changed[63] = changed[63].merge(bounds);
            }
        };
        ask.walls_in(area, |id, key, bounds| {
            if let Some(old) = self.walls.insert(id, Wall { key, bounds, seen: true }) {
                if old.key == key && old.bounds == bounds {
                    return;
                }
                add(old.bounds);
            }
            if !first {
                add(bounds);
            }
        });
        self.walls.retain(|_, wall| {
            if !wall.seen {
                add(wall.bounds);
                return false;
            }
            wall.seen = false;
            true
        });
        changed
    }
}
