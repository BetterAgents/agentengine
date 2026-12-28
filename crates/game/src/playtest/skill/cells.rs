//! Keep the destination on the bot. Trying a move on a copy of the game
//! must neither consume the next turn nor choose another destination.
use agentengine_core::Vec3;
use agentengine_scene::{Cell, Map};
use agentengine_world::Random;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(super) struct Trip {
    files: u64,
    stops: VecDeque<Vec3>,
}

impl Trip {
    pub(super) fn next(&mut self, map: &Map, at: Vec3, random: &mut Random) -> Option<Vec3> {
        if self.files != map.files_hash() {
            self.files = map.files_hash();
            self.stops.clear();
        }
        let mut goal = self.stops.front().copied();
        if let Some(mut target) = goal {
            target.y = at.y;
            let tolerance = if self.stops.len() == 1 { 1. } else { 0.15 * map.cell_size() };
            if at.distance_to(target) <= tolerance.min(0.25 * map.cell_size()) {
                let cell = map.at(target)?;
                if !map.is_live(&cell) {
                    return None;
                }
                self.stops.pop_front();
                goal = self.stops.front().copied();
            }
        }
        if goal.is_none() {
            self.stops = route(map, at, random)?;
            goal = self.stops.front().copied();
        }
        // The same target works on slopes and on level terrain.
        goal.map(|target| Vec3::new(target.x, at.y, target.z))
    }
}

fn route(map: &Map, at: Vec3, random: &mut Random) -> Option<VecDeque<Vec3>> {
    let Cell::Grid(x, z) = map.at(at)? else { return None };
    let home = (x, z);
    let mut from = BTreeMap::from([(home, home)]);
    let mut queue = VecDeque::from([home]);
    let mut choices = Vec::new();
    while let Some((x, z)) = queue.pop_front() {
        for (dx, dz) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
            let (Some(i), Some(j)) = (x.checked_add(dx), z.checked_add(dz)) else { continue };
            if !from.contains_key(&(i, j)) && map.scene(&Cell::Grid(i, j)).is_some() {
                from.insert((i, j), (x, z));
                choices.push((i, j));
                queue.push_back((i, j));
            }
        }
    }
    if choices.is_empty() {
        return None;
    }
    let mut next = choices[random.whole(0, choices.len() as i64 - 1) as usize];
    let centre = |index: i32| ((f64::from(index) + 0.5) * map.cell_size()) as f32;
    let mut stops = VecDeque::new();
    while next != home {
        let point = Vec3::new(centre(next.0), at.y, centre(next.1));
        if !stops.is_empty() {
            stops.push_back(point);
        }
        stops.push_front(point);
        next = from[&next];
    }
    stops.push_back(at);
    Some(stops)
}
