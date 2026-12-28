//! A graph shared by all sounds. The search starts at the ear. Each sound only
//! has to pull the last few candidate ways tight through their rectangles.
use super::{BENDS, Finder, Rays, Route};
use crate::Opening;
use crate::sound::space::{Box3, in_space};
use agentengine_core::{Fault, Transform3D, Vec3};
use agentengine_reflect::closest;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// The room graph and the most recent complete probes of its openings.
#[derive(Default)]
pub struct Doors {
    rooms: Vec<Room>,
    marks: Vec<Mark>,
    doors: Vec<Door>,
    edges: Vec<Vec<usize>>,
    ways: Vec<Vec<Chain>>,
    metre: f32,
    flat: bool,
    physics: bool,
    next: usize,
    generation: u64,
    faults: Vec<Fault>,
}

struct Room {
    entity: Entity,
    name: String,
    inverse: Transform3D,
    half: Vec3,
    volume: f32,
}

struct Mark {
    entity: Entity,
    at: Transform3D,
    name: String,
    opening: Opening,
}

/// Measured once for everybody, in sets of five. The last complete set counts
/// while a new one is in progress.
struct Door {
    entity: Entity,
    rooms: [usize; 2],
    shape: Rectangle,
    open: Option<f32>,
    partial: u8,
    free: u8,
    asked: u64,
    wanted: bool,
}

/// The centre and two half-edges. In the plane a mark is a single segment.
struct Rectangle {
    center: Vec3,
    x: Vec3,
    y: Vec3,
    normal: Vec3,
}

#[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Chain {
    count: usize,
    doors: [usize; BENDS],
}

impl Chain {
    fn steps(&self) -> &[usize] {
        &self.doors[..self.count]
    }
}

/// The next room for the second echo slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Neighbor {
    pub room: Entity,
    pub opening: Entity,
    pub center: Vec3,
    pub open: f32,
}

fn openings(world: &World, flat: bool) -> impl Iterator<Item = (Entity, Transform3D, &Opening)> {
    world.all::<Opening>().filter_map(move |(entity, opening)| {
        let is_flat = world.has::<Transform2>(entity);
        if (is_flat || world.has::<Transform>(entity)) && flat != is_flat {
            return None;
        }
        let at = if flat { in_space(world, entity) } else { world.global(entity) };
        Some((entity, at, opening))
    })
}

fn boxes(rooms: &[Box3], flat: bool) -> impl Iterator<Item = (&Box3, Vec3)> {
    rooms.iter().filter_map(move |room| {
        let half = room.half?;
        (half.is_finite()
            && half.x > 0.
            && half.y > 0.
            && (flat || half.z > 0.)
            && room.inverse.is_finite()
            && room.volume.is_finite()
            && room.volume > 0.)
            .then_some((room, half))
    })
}

impl Doors {
    /// Report invalid marks once per change of geometry.
    pub fn take_faults(&mut self) -> Vec<Fault> {
        std::mem::take(&mut self.faults)
    }

    /// Compare actual poses, including parents. A moving source can change the
    /// world's transform version every picture without moving any openings.
    pub(super) fn refresh(&mut self, ask: &Rays, rooms: &[Box3]) -> bool {
        let world = ask.around.world;
        let flat = ask.flat;
        let boxes = || boxes(rooms, flat);
        let openings = || world.into_iter().flat_map(|w| openings(w, flat));
        let name = |entity| world.and_then(|world| world.name(entity)).unwrap_or("");
        if self.metre == ask.metre
            && self.flat == flat
            && self.physics == ask.physics
            && boxes()
                .map(|(r, h)| (r.entity, name(r.entity), r.inverse, h))
                .eq(self.rooms.iter().map(|r| (r.entity, r.name.as_str(), r.inverse, r.half)))
            && openings()
                .map(|(e, at, o)| (e, name(e), at, o))
                .eq(self.marks.iter().map(|m| (m.entity, m.name.as_str(), m.at, &m.opening)))
        {
            return false;
        }
        self.metre = ask.metre;
        self.flat = flat;
        self.physics = ask.physics;
        self.generation = self.generation.wrapping_add(1);
        self.rooms = boxes()
            .map(|(r, half)| Room {
                entity: r.entity,
                name: name(r.entity).to_owned(),
                inverse: r.inverse,
                half,
                volume: r.volume,
            })
            .collect();
        self.marks = openings()
            .map(|(entity, at, opening)| Mark { entity, at, name: name(entity).to_owned(), opening: opening.clone() })
            .collect();
        self.edges = vec![Vec::new(); self.rooms.len() + 1];
        self.ways = vec![Vec::new(); self.edges.len()];
        self.doors.clear();
        self.faults.clear();
        self.next = 0;
        for mark in &self.marks {
            match self.door(mark) {
                Err(fault) => self.faults.push(fault),
                Ok(door) => {
                    for room in door.rooms {
                        self.edges[room].push(self.doors.len());
                    }
                    self.doors.push(door);
                }
            }
        }
        true
    }

    fn door(&self, mark: &Mark) -> Result<Door, Fault> {
        let opening = &mark.opening;
        let fault = |cause: &str| {
            let name = if mark.name.is_empty() { format!("#{}", mark.entity.index()) } else { mark.name.clone() };
            Fault::new(format!("opening `{name}`: {cause}"))
        };
        let orientation = if self.flat {
            "put its local X along the opening so the two sides lie in different rooms"
        } else {
            "put its local X along the width and local Z across the wall between the rooms"
        };
        let shape = Rectangle::new(mark, self.flat).ok_or_else(|| {
            fault("its size or transform does not give it a finite width and height")
                .fix(format!("give it a positive size and scale, and {orientation}"))
        })?;
        let mut rooms = [self.rooms.len(); 2];
        if opening.rooms.is_empty() {
            let across = shape.normal * (0.3 * f64::from(self.metre));
            rooms = [self.room(shape.center - across), self.room(shape.center + across)];
        } else {
            if opening.rooms.len() > 2 {
                return Err(fault("it names more than two rooms")
                    .fix("name one room and leave the other side outside, or name two rooms"));
            }
            for (index, name) in opening.rooms.iter().enumerate() {
                let known = || self.rooms.iter().map(|room| room.name.as_str()).filter(|s| !s.is_empty());
                let Some(which) = self.rooms.iter().position(|room| !name.is_empty() && room.name == *name) else {
                    let suggestion = closest(name, known());
                    let fix =
                        if suggestion.is_empty() { "name a room with a size on this side".into() } else { suggestion };
                    return Err(fault(&format!("no room is called `{name}`")).fix(fix));
                };
                rooms[index] = which;
            }
        }
        if rooms[0] == rooms[1] {
            let same = self.rooms.get(rooms[0]).map_or("outside", |room| room.name.as_str());
            return Err(fault(&format!("both sides are in `{same}`")).fix(orientation));
        }
        Ok(Door {
            entity: mark.entity,
            rooms,
            shape,
            open: (!self.physics).then_some(if opening.open { 1. } else { 0. }),
            partial: 0,
            free: 0,
            asked: 0,
            wanted: false,
        })
    }

    /// Smallest enclosing box first. The final node is outside.
    fn room(&self, at: Vec3) -> usize {
        self.rooms
            .iter()
            .position(|room| {
                let p = (room.inverse * at).abs();
                p.x <= room.half.x && p.y <= room.half.y && (self.flat || p.z <= room.half.z)
            })
            .unwrap_or(self.rooms.len())
    }

    /// Dijkstra, with the two shortest prefixes per room. Keep every last
    /// doorway to the destination since the source can be next to any of them.
    pub(super) fn start(&mut self, ear: Vec3, range: f32, echo: bool) {
        for ways in &mut self.ways {
            ways.clear();
        }
        let origin = self.room(ear);
        for door in &mut self.doors {
            door.wanted = echo && door.rooms.contains(&origin);
        }
        if self.doors.is_empty() {
            return;
        }
        let mut seen = vec![0u8; self.edges.len()];
        // Nonnegative floats have the same order as their unsigned bits.
        let mut queue = BinaryHeap::from([Reverse((false, 0u32, origin, Chain::default()))]);
        while let Some(Reverse((closed, cost, room, path))) = queue.pop() {
            if seen[room] >= 2 || path.count == BENDS {
                continue;
            }
            seen[room] += 1;
            let from = path.steps().last().map_or(ear, |&i| self.doors[i].shape.center);
            for &index in &self.edges[room] {
                let door = &self.doors[index];
                let next = door.other(room);
                if next == origin || path.steps().iter().any(|&i| self.doors[i].rooms.contains(&next)) {
                    continue;
                }
                let mut chain = path;
                chain.doors[chain.count] = index;
                chain.count += 1;
                // The centre distance orders the search. Only the tightened path
                // decides the range: the near edge of a wide door may be in reach.
                let length = f32::from_bits(cost) + from.distance_to(door.shape.center) as f32;
                let radius = door.shape.x.length() + door.shape.y.length();
                if ear.distance_to(door.shape.center) - radius > f64::from(range * self.metre) {
                    continue;
                }
                self.ways[next].push(chain);
                // A closed link still needs a turn at the probes, even in the
                // middle of a longer way. Reach it after the open prefixes.
                queue.push(Reverse((closed || door.open == Some(0.), length.to_bits(), next, chain)));
            }
        }
    }

    /// Mark the entire chain for the shared probes, including a door now closed.
    pub(super) fn want(&mut self, sound: Vec3) -> bool {
        let room = self.room(sound);
        let ways = &self.ways[room];
        for chain in ways {
            for &index in chain.steps() {
                self.doors[index].wanted = true;
            }
        }
        !ways.is_empty()
    }

    /// A moving shutter or a crate covering the mark takes precedence over
    /// Opening.open. Stop even in the middle of a set if the last ray was spent.
    pub(super) fn measure(&mut self, ask: &Rays, picture: u64) {
        if !self.physics {
            return;
        }
        let count = self.doors.len();
        let need = self.doors.iter().filter(|door| door.wanted).count() * 5;
        let every_picture = need + 13 <= ask.remaining() as usize;
        for _ in 0..count {
            let door = &mut self.doors[self.next];
            if door.wanted && (every_picture || door.open.is_none() || picture.saturating_sub(door.asked) >= 3) {
                while door.partial < 5 {
                    let p = door.shape.sample(door.partial);
                    let across = door.shape.normal * (0.3 * f64::from(ask.metre));
                    let Ok(wall) = ask.try_wall_between(p - across, p + across) else { return };
                    door.free += u8::from(wall.is_none());
                    door.partial += 1;
                }
                let open = f32::from(door.free) / 5.;
                if door.open != Some(open) {
                    self.generation = self.generation.wrapping_add(1);
                }
                door.open = Some(open);
                door.asked = picture;
                door.free = 0;
                door.partial = 0;
            }
            self.next = (self.next + 1) % count;
        }
    }

    /// No set of probes across a shape change may outlive that shape.
    pub(super) fn invalidate(&mut self) {
        if self.physics {
            for door in &mut self.doors {
                door.partial = 0;
                door.free = 0;
                if door.open.take().is_some() {
                    self.generation = self.generation.wrapping_add(1);
                }
            }
        }
    }

    /// Changes when a room, opening, transform or measured aperture changes.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The largest adjacent room behind an open door, for the directional echo.
    pub fn neighbor(&self, ear: Vec3) -> Option<Neighbor> {
        let from = self.room(ear);
        let candidates = self.edges.get(from)?.iter().filter_map(|&index| {
            let door = &self.doors[index];
            let open = door.open.filter(|v| *v > 0.)?;
            let room = self.rooms.get(door.other(from))?;
            let center = door.shape.center;
            Some((room.volume, Neighbor { room: room.entity, opening: door.entity, center, open }))
        });
        candidates.max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.open.total_cmp(&b.1.open))).map(|(_, next)| next)
    }

    fn tighten(&self, chain: &Chain, ear: Vec3, sound: Vec3) -> Option<Route> {
        let mut points = [Vec3::ZERO; BENDS + 2];
        points[0] = ear;
        points[chain.count + 1] = sound;
        let mut open = 1.;
        for (i, &index) in chain.steps().iter().enumerate() {
            let door = &self.doors[index];
            open *= door.open?;
            if open == 0. {
                return None;
            }
            points[i + 1] = door.shape.center;
        }
        for _ in 0..if chain.count == 1 { 1 } else { 3 } {
            for (i, &index) in chain.steps().iter().enumerate() {
                points[i + 1] = self.doors[index].shape.between(points[i], points[i + 2]);
            }
        }
        let mut route = Route::through(ear, &points[1..=chain.count], sound, self.metre, open)?;
        for (via, &index) in route.via.iter_mut().zip(chain.steps()) {
            *via = Some(self.doors[index].entity);
        }
        Some(route)
    }
}

impl Finder for Doors {
    fn routes(&mut self, _ask: &Rays, ear: Vec3, sound: Vec3, range: f32) -> Option<Route> {
        let mut best: [Option<Route>; 2] = [None, None];
        for chain in self.ways.get(self.room(sound))? {
            let Some(mut route) = self.tighten(chain, ear, sound).filter(|way| way.length <= range) else { continue };
            for slot in &mut best {
                if slot.is_none_or(|old| (route.loss[0], route.length) < (old.loss[0], old.length)) {
                    let Some(old) = slot.replace(route) else { break };
                    route = old;
                }
            }
        }
        let first = best[0]?;
        Some(best[1].map_or(first, |other| first.together(other, self.metre)))
    }
}

impl Door {
    fn other(&self, room: usize) -> usize {
        if self.rooms[0] == room { self.rooms[1] } else { self.rooms[0] }
    }
}

impl Rectangle {
    fn new(mark: &Mark, flat: bool) -> Option<Self> {
        let size = mark.opening.size;
        if !size.is_finite() || size.x <= 0. || (!flat && size.y <= 0.) || !mark.at.is_finite() {
            return None;
        }
        let x = mark.at.basis.x() * (size.x() * 0.5);
        let y = if flat { Vec3::ZERO } else { mark.at.basis.y() * (size.y() * 0.5) };
        let center = mark.at.origin + y;
        let normal = if flat { Vec3::new(-x.y, x.x, 0.) } else { x.cross(y) }.normalized();
        (center.is_finite() && x.is_finite() && y.is_finite() && normal.is_normalized()).then_some(Self {
            center,
            x,
            y,
            normal,
        })
    }

    fn sample(&self, i: u8) -> Vec3 {
        let [x, y] = [[0., 0.], [-0.8, -0.5], [0.8, 0.5], [-0.4, 0.5], [0.4, -0.5]][i as usize];
        self.center + self.x * x + self.y * y
    }

    /// Reflect one end if both are on the same side. The straight intersection
    /// minimizes the sum in the plane. Outside the rectangle the minimum is on
    /// an edge. This also handles a skew from a scaled parent.
    fn between(&self, a: Vec3, b: Vec3) -> Vec3 {
        let Self { center, x, y, normal } = *self;
        if y == Vec3::ZERO {
            return segment(center, x, a, b);
        }
        let (da, db) = ((a - center).dot(normal), (b - center).dot(normal));
        let t = da.abs() / (da.abs() + db.abs()).max(1e-12);
        let point = (a - normal * da).lerp(b - normal * db, t);
        let p = point - center;
        let area = x.cross(y).length();
        if p.cross(y).length() <= area && p.cross(x).length() <= area {
            return point;
        }
        let mut best = center;
        let mut cost = f64::INFINITY;
        for (at, axis) in [(center - x, y), (center + x, y), (center - y, x), (center + y, x)] {
            let p = segment(at, axis, a, b);
            let distance = a.distance_to(p) + b.distance_to(p);
            if distance < cost {
                (best, cost) = (p, distance);
            }
        }
        best
    }
}

/// Unfold around a line. The perpendicular distances give the ratio in
/// which the optimal point divides the projections of the two ends.
fn segment(center: Vec3, half: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let unit = half.normalized();
    let (a, b) = (a - center, b - center);
    let (x, y) = (a.dot(unit), b.dot(unit));
    let (da, db) = ((a - unit * x).length(), (b - unit * y).length());
    let s = x + (y - x) * da / (da + db).max(1e-12);
    let size = half.length();
    center + unit * s.clamp(-size, size)
}
