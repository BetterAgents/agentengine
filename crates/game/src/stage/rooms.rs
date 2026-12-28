//! Only a complete, explicitly enclosed space can hide its contents.
use super::{Places, Stage, around, render, scenery};
use agentengine_core::{Aabb, Transform3D, Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_scene::{Cell, Map};
use agentengine_world::World;
use std::collections::BTreeMap;

/// A doorway or window. Put its origin at the bottom centre and its width along local X.
/// Mark every gap in an opaque shell. Leave `open` true while any part of it is open.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Opening {
    /// Width and height of the whole gap, including its frame.
    pub size: Vec2,
    pub open: bool,
    /// One named room and the outside, or two named rooms on opposite sides.
    /// Empty on the entry markers of a map place with a single sized [`crate::Room`].
    pub rooms: Vec<String>,
}

impl Default for Opening {
    fn default() -> Self {
        Self { size: Vec2::new(2., 2.5), open: true, rooms: Vec::new() }
    }
}

fn point(v: Vec3) -> [f64; 3] {
    v.to_array().map(f64::from)
}

impl Opening {
    fn rectangle(&self, place: Transform3D, rooms: [Option<usize>; 2]) -> render::Opening {
        let place = render::Pose::from(place);
        let (x, y) = (f64::from(self.size.x) / 2., f64::from(self.size.y));
        let corners = [[-x, 0.], [x, 0.], [x, y], [-x, y]].map(|[x, y]| place.apply([x, y, 0.]));
        render::Opening { rooms, corners, open: self.open }
    }
}

impl Stage {
    pub(super) fn rooms(
        &self,
        world: &World,
        map: Option<&Map>,
        places: &Places,
        weight: f64,
    ) -> Option<render::Rooms> {
        world.first::<Opening>()?;
        let at = |id| places.global(world, id, weight);
        let mut layout = render::Rooms::default();
        let mut named = BTreeMap::new();
        let mut enclosed = BTreeMap::new();
        // A sound volume alone says nothing about visibility. Include only rooms
        // named by an opening, or the unique sized room of a marked place.
        let include = |id, layout: &mut render::Rooms| {
            let size = world.get::<crate::Room>(id)?.size?;
            if !size.is_finite() || size.x <= 0. || size.y <= 0. || size.z <= 0. {
                return None;
            }
            // The corners of a rotated room's bounding box are outside
            // its walls. Only allow roundoff within the edge tolerance.
            let place = at(id);
            for row in place.basis.rows {
                if (0..3).filter(|&i| (row[i] * size[i]).abs() > 0.0005).count() != 1 {
                    return None;
                }
            }
            let bounds = around(place, Aabb::new(size * -0.5, size));
            let index = layout.boxes.len();
            layout.boxes.push(render::RoomBox { min: point(bounds.position), max: point(bounds.end()) });
            Some(index)
        };
        for (id, opening) in world.all::<Opening>() {
            if !opening.size.is_finite() || opening.size.x <= 0. || opening.size.y <= 0. {
                return None;
            }
            if opening.rooms.is_empty() {
                continue;
            }
            let mut sides = [None; 2];
            for (side, name) in opening.rooms.iter().enumerate() {
                let target = world.find(name)?;
                let index = match named.get(&target) {
                    Some(&index) => index,
                    None => {
                        let index = include(target, &mut layout)?;
                        named.insert(target, index);
                        index
                    }
                };
                *sides.get_mut(side)? = Some(index);
                if let Some(map) = map {
                    for cell in [map.owner(id), map.owner(target)].into_iter().flatten() {
                        if !map.fully_present(cell) {
                            return None;
                        }
                        layout.walls.push((index, scenery::cell(cell).name));
                    }
                }
            }
            layout.openings.push(opening.rectangle(at(id), sides));
        }
        if let Some(map) = map {
            let mut rooms = BTreeMap::new();
            for (id, room) in world.all::<crate::Room>() {
                if room.size.is_some()
                    && let Some(cell @ Cell::Place(_)) = map.owner(id)
                {
                    rooms.entry(cell).and_modify(|one| *one = None).or_insert(Some(id));
                }
            }
            for (cell, room) in rooms {
                let Some(room) = room else { continue };
                if named.contains_key(&room) || !map.fully_present(cell) {
                    continue;
                }
                let doors: Vec<_> = map.entrances(cell).collect();
                if doors.is_empty()
                    || !doors.iter().all(|&id| {
                        world.get::<Opening>(id).is_some_and(|opening| opening.rooms.is_empty())
                            && map.owner(id).is_some_and(|wall| map.fully_present(wall))
                    })
                {
                    continue;
                }
                let index = include(room, &mut layout)?;
                enclosed.insert(scenery::cell(cell), index);
                for id in doors {
                    layout.walls.push((index, scenery::cell(map.owner(id)?).name));
                    layout.openings.push(world.get::<Opening>(id)?.rectangle(at(id), [Some(index), None]));
                }
            }
        }
        if layout.boxes.is_empty() {
            return None;
        }
        let inside = |owner: &usize| {
            let mut parent = world.parent(self.items[*owner].entity);
            while let Some(p) = parent {
                if let Some(&index) = named.get(&p) {
                    return Some(index);
                }
                parent = world.parent(p);
            }
            None
        };
        for group in &self.groups {
            let Some(node) = group.node else { continue };
            // Groups already separate cells. A whole place only needs one
            // lookup per draw, even for thousands of repeated props.
            if let Some(&room) = group.key.cell.as_ref().and_then(|cell| enclosed.get(cell)) {
                layout.members.insert(node, room);
            } else if !named.is_empty()
                && let Some((first, others)) = group.owners.split_first()
                && let Some(room) = inside(first)
                && others.iter().all(|owner| inside(owner) == Some(room))
            {
                layout.members.insert(node, room);
            }
        }
        Some(layout)
    }
}
