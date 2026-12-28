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
        let (x, y) = (self.size.x / 2., self.size.y);
        let corners = [[-x, 0.], [x, 0.], [x, y], [-x, y]].map(|[x, y]| point(place * Vec3::new(x, y, 0.)));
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
            let bounds = around(at(id), Aabb::new(size * -0.5, size));
            let index = layout.boxes.len();
            layout.boxes.push(render::RoomBox { min: point(bounds.position), max: point(bounds.end()) });
            Some(index)
        };
        for (id, opening) in world.all::<Opening>() {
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
                if let Some(cell) = map.and_then(|map| map.owner(id)) {
                    layout.walls.push((index, scenery::cell(cell).name));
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
                enclosed.insert(cell, index);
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
            let id = self.items[*owner].entity;
            if !named.is_empty() {
                let mut parent = world.parent(id);
                while let Some(p) = parent {
                    if let Some(&index) = named.get(&p) {
                        return Some(index);
                    }
                    parent = world.parent(p);
                }
            }
            enclosed.get(map?.owner(id)?).copied()
        };
        for group in &self.groups {
            if let Some(node) = group.node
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
