//! A graph shared by all sounds. The search starts at the ear. Each sound only
//! has to pull the last few candidate ways tight through their rectangles.
use super::{BENDS, Finder, Rays, Route};
use crate::Opening;
use crate::sound::rays::Exhausted;
use crate::sound::space::{Box3, in_space};
use agentengine_core::{Aabb, Fault, Transform3D, Vec3};
use agentengine_reflect::closest;
use agentengine_scene::{Cell, Map};
use agentengine_world::{Entity, Transform, Transform2, World};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

// A range rejection or a cached check may cost no rays. Give every voice a
// first candidate, then limit the extra work even in a highly connected graph.
const EXTRA_PER_PICTURE: usize = 256;
const EXTRA_PER_VOICE: usize = 32;

/// The room graph and the most recent complete probes of its openings.
#[derive(Default)]
pub struct Doors {
    rooms: Vec<Room>,
    marks: Vec<Mark>,
    doors: Vec<Door>,
    edges: Vec<Vec<usize>>,
    ways: Vec<Ways>,
    /// Other prefixes reaching the same doorway from the same side. Keep
    /// them once, without multiplying every later branch of the graph.
    later: HashMap<(usize, usize), Vec<Chain>>,
    ear: Vec3,
    metre: f32,
    flat: bool,
    physics: bool,
    next: usize,
    priority: Option<(usize, Chain)>,
    /// Give the ordinary aperture cursor a pass between complete sweeps.
    warmup: bool,
    probe_turn: bool,
    approach: u32,
    /// Checks for distinct approaches, including those still waiting for probes.
    active: u32,
    /// Of those, approaches whose apertures were known before this picture.
    ready: u32,
    pub(super) keep_proven: bool,
    extra: usize,
    single: Choice,
    generation: u64,
    faults: Vec<(Entity, Fault)>,
    /// For which cell of the map the fault of a mark waits.
    waits: HashMap<Entity, Cell>,
    /// A part of a way can be shared by several voices and can take several
    /// pictures to finish. Only exact endpoints in unchanged geometry match.
    legs: Legs,
    #[cfg(test)]
    pub(super) attempts: usize,
    #[cfg(test)]
    pub(super) retries: usize,
}

struct Room {
    entity: Entity,
    name: String,
    inverse: Transform3D,
    half: Vec3,
    volume: f32,
}

#[derive(Clone, Default)]
struct Ways {
    chains: Vec<Chain>,
    /// The apertures for this destination, including deferred approaches.
    /// All voices in the room share the same list.
    probes: Vec<usize>,
    /// Set after the shared probe pass, on the first request for this room.
    measured: Option<bool>,
    /// A single route can share all its checks at exactly equal endpoints.
    sources: Vec<Vec3>,
    checks: u32,
    ready: bool,
}

impl Ways {
    /// Keep each continuation together even when Dijkstra expands different
    /// entrances at the shared doorway. The last mark decides first.
    fn order(&mut self) {
        self.chains.sort_unstable_by(|a, b| a.steps().iter().rev().cmp(b.steps().iter().rev()));
    }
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
    /// Bit i is set when the ith probe passed all the way through the aperture.
    clear: u8,
    /// A solid may cover an edge even when all five probes passed.
    panel: bool,
    /// Aim the final two probes along the first listener-to-source crossing.
    target: Option<Vec3>,
    /// Keep the old points until their replacements have both been tested.
    pair: Option<[Vec3; 2]>,
    pending: Option<[Vec3; 2]>,
    /// A moving mark or solid discarded a complete or partial measurement.
    interrupted: bool,
    /// Ear for which the approach to a clear point on this mark was proved.
    audible: Option<Vec3>,
    partial: u8,
    free: u8,
    asked: u64,
    wanted: bool,
}

/// The two outer ends may sit inside their own colliders. No other end may.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum End {
    Ear,
    Inside,
    Source,
}

#[derive(Default)]
struct Legs {
    picture: u64,
    seen: HashMap<([u32; 3], [u32; 3], End), (u64, bool)>,
}

impl Legs {
    fn clear(&mut self, ask: &Rays, from: Vec3, to: Vec3, end: End) -> Result<bool, Exhausted> {
        let key = (from.to_array().map(f32::to_bits), to.to_array().map(f32::to_bits), end);
        if let Some((picture, clear)) = self.seen.get_mut(&key) {
            *picture = self.picture;
            return Ok(*clear);
        }
        let clear = ask.try_wall_between(from, to)?.is_none_or(|wall| match end {
            End::Ear => wall.near <= 0. && wall.far > 0.,
            End::Source => wall.far <= 0. && wall.near > 0.,
            End::Inside => false,
        });
        self.seen.insert(key, (self.picture, clear));
        Ok(clear)
    }
}

/// The centre and two half-edges. In the plane a mark is a single segment.
#[derive(PartialEq)]
struct Rectangle {
    center: Vec3,
    x: Vec3,
    y: Vec3,
    normal: Vec3,
}

#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct Chain {
    count: usize,
    doors: [usize; BENDS],
}

/// Keep the cursor with the voice. Another voice reaching this room may
/// have an entirely different set of clear approaches.
#[derive(Default)]
pub(super) struct Choice {
    next: usize,
    sweep: usize,
    /// How often this voice has had first use of the approach budget.
    pub(super) turn: usize,
    previous: [Option<Chain>; 2],
}

#[derive(Default)]
struct Alternatives {
    left: usize,
    sweep: usize,
    seen: HashSet<Chain>,
    pending: VecDeque<Deferred>,
}

/// One list of prefixes reaching the same join. Draw a single prefix at a
/// time so another join can submit its own approach before this one runs out.
struct Deferred {
    way: Chain,
    join: usize,
    room: usize,
    next: usize,
    left: usize,
}

impl Chain {
    fn steps(&self) -> &[usize] {
        &self.doors[..self.count]
    }

    /// An edit can remove or reorder marks, and either endpoint can change
    /// rooms. Reuse a sequence only if it is still a simple path between them.
    fn connects(&self, doors: &[Door], mut room: usize, end: usize) -> bool {
        let mut visited = [room; BENDS + 1];
        for (pos, &i) in self.steps().iter().enumerate() {
            let Some(door) = doors.get(i).filter(|door| door.rooms.contains(&room)) else { return false };
            room = door.other(room);
            if visited[..=pos].contains(&room) {
                return false;
            }
            visited[pos + 1] = room;
        }
        room == end
    }

    /// Join to a known continuation only if it still fits and visits no
    /// room from the new prefix twice.
    fn then(mut self, doors: &[Door], mut room: usize, rest: &[usize]) -> Option<Self> {
        if self.count + rest.len() > BENDS {
            return None;
        }
        for &index in rest {
            room = doors[index].other(room);
            if self.steps().iter().any(|&i| doors[i].rooms.contains(&room)) {
                return None;
            }
            self.doors[self.count] = index;
            self.count += 1;
        }
        Some(self)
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
    /// Report invalid marks once per change of geometry. In a streamed map a mark can be there before the room behind
    /// it. What is wrong with it is told when its place and its own cell have come as a whole.
    pub fn take_faults(&mut self, map: Option<&Map>) -> Vec<Fault> {
        if self.faults.is_empty() {
            return Vec::new();
        }
        if let Some(map) = map {
            let away = |cell: &Cell| !map.fully_present(cell);
            // Every tick comes here, and a house far from its rooms waits for long. So it asks for its one cell, and
            // the map is only searched for a fault that is new or whose cell has come.
            self.waits.retain(|_, cell| away(cell));
            if self.faults.iter().all(|(mark, _)| self.waits.contains_key(mark)) {
                return Vec::new();
            }
            let faults = &self.faults;
            for cell in map.cells().filter(|cell| matches!(cell, Cell::Place(_)) && away(cell)) {
                let marks = map.entrances(cell).filter(|mark| faults.iter().any(|(bad, _)| bad == mark));
                self.waits.extend(marks.map(|mark| (mark, cell.clone())));
            }
            let own = faults.iter().filter_map(|(mark, _)| Some((*mark, map.owner(*mark)?)));
            self.waits.extend(own.filter(|(_, cell)| away(cell)).map(|(mark, cell)| (mark, cell.clone())));
        }
        let waits = |mark: &Entity| map.is_some() && self.waits.contains_key(mark);
        let (later, now): (Vec<_>, _) = std::mem::take(&mut self.faults).into_iter().partition(|(mark, _)| waits(mark));
        self.faults = later;
        now.into_iter().map(|(_, fault)| fault).collect()
    }

    pub(super) fn same_space(&self, ask: &Rays) -> bool {
        self.metre == ask.metre && self.flat == ask.flat && self.physics == ask.physics
    }

    /// Compare actual poses, including parents. A moving source can change the
    /// world's transform version every picture without moving any openings.
    pub(super) fn matches(&self, ask: &Rays, rooms: &[Box3]) -> bool {
        let world = ask.around.world;
        let flat = ask.flat;
        let name = |entity| world.and_then(|world| world.name(entity)).unwrap_or("");
        self.same_space(ask)
            && boxes(rooms, flat)
                .map(|(r, h)| (r.entity, name(r.entity), r.inverse, h))
                .eq(self.rooms.iter().map(|r| (r.entity, r.name.as_str(), r.inverse, r.half)))
            && world
                .into_iter()
                .flat_map(|w| openings(w, flat))
                .map(|(e, at, o)| (e, name(e), at, o.size, &o.rooms, ask.physics || o.open))
                .eq(self.marks.iter().map(|m| {
                    (m.entity, m.name.as_str(), m.at, m.opening.size, &m.opening.rooms, ask.physics || m.opening.open)
                }))
    }

    pub(super) fn refresh(&mut self, ask: &Rays, rooms: &[Box3]) -> bool {
        if self.matches(ask, rooms) {
            return false;
        }
        let world = ask.around.world;
        let flat = ask.flat;
        let name = |entity| world.and_then(|world| world.name(entity)).unwrap_or("");
        // A moving mark changes the graph, but leaves all the other probe
        // sets (including unfinished ones) and the exact leg checks valid.
        let next = self.doors.get(self.next).map(|door| (door.entity, door.partial));
        let mut saved = if ask.physics && self.same_space(ask) {
            self.doors.drain(..).map(|door| (door.entity, door)).collect::<HashMap<_, _>>()
        } else {
            self.doors.clear();
            self.legs.seen.clear();
            HashMap::new()
        };
        self.metre = ask.metre;
        self.flat = flat;
        self.physics = ask.physics;
        self.generation = self.generation.wrapping_add(1);
        self.rooms = boxes(rooms, flat)
            .map(|(r, half)| Room {
                entity: r.entity,
                name: name(r.entity).to_owned(),
                inverse: r.inverse,
                half,
                volume: r.volume,
            })
            .collect();
        self.marks = world
            .into_iter()
            .flat_map(|w| openings(w, flat))
            .map(|(entity, at, opening)| Mark { entity, at, name: name(entity).to_owned(), opening: opening.clone() })
            .collect();
        self.edges = vec![Vec::new(); self.rooms.len() + 1];
        self.ways = vec![Ways::default(); self.edges.len()];
        self.later.clear();
        self.faults.clear();
        for mark in &self.marks {
            match self.door(mark) {
                Err(fault) => self.faults.push((mark.entity, fault)),
                Ok(mut door) => {
                    if let Some(old) = saved.remove(&door.entity) {
                        if door.shape == old.shape {
                            door = Door { rooms: door.rooms, wanted: false, ..old };
                        } else {
                            door.interrupted = old.interrupted || old.open.is_some() || old.partial > 0;
                        }
                    }
                    if let Some((entity, partial)) = next
                        && entity == door.entity
                    {
                        // A lost partial set has already taken a turn. Do not
                        // keep restarting it ahead of a stationary aperture.
                        self.next = self.doors.len() + usize::from(partial > 0 && door.partial == 0);
                    }
                    for room in door.rooms {
                        self.edges[room].push(self.doors.len());
                    }
                    self.doors.push(door);
                }
            }
        }
        if self.next >= self.doors.len() {
            self.next = 0;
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
            clear: 0,
            panel: false,
            target: None,
            pair: None,
            pending: None,
            interrupted: false,
            audible: None,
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

    /// The bounding box must include the whole aperture and the two outside
    /// faces, even for a wide mark whose centre is beyond the source's range.
    pub(super) fn area(&self, mut area: Aabb, ear: Vec3, range: f32, echo: bool) -> Aabb {
        let origin = echo.then(|| self.room(ear));
        for door in &self.doors {
            if door.shape.in_range(ear, range * self.metre) || origin.is_some_and(|room| door.rooms.contains(&room)) {
                area = area.merge(door.shape.bounds(self.metre));
            }
        }
        area
    }

    /// Dijkstra. Expand the first two prefixes through each directed doorway
    /// now, and resume the others if a complete way fails its checks.
    pub(super) fn start(&mut self, ear: Vec3, range: f32, echo: bool) {
        self.ear = ear;
        self.later.clear();
        self.priority = None;
        self.approach = 0;
        self.active = 0;
        self.ready = 0;
        self.keep_proven = false;
        self.extra = EXTRA_PER_PICTURE;
        #[cfg(test)]
        {
            self.attempts = 0;
            self.retries = 0;
        }
        for ways in &mut self.ways {
            ways.chains.clear();
            ways.probes.clear();
            ways.sources.clear();
            ways.measured = None;
        }
        let origin = self.room(ear);
        for door in &mut self.doors {
            door.target = None;
            door.wanted = echo && door.rooms.contains(&origin);
        }
        if self.doors.is_empty() {
            return;
        }
        let mut seen = vec![[0u8; 2]; self.doors.len()];
        // Nonnegative floats have the same order as their unsigned bits.
        let mut queue = BinaryHeap::from([Reverse((false, 0u32, origin, Chain::default()))]);
        while let Some(Reverse((closed, cost, room, path))) = queue.pop() {
            if path.count == BENDS {
                continue;
            }
            let mut from = ear;
            if let Some(&i) = path.steps().last() {
                let door = &self.doors[i];
                let visits = &mut seen[i][usize::from(door.rooms[1] == room)];
                if *visits >= 2 {
                    self.later.entry((i, room)).or_default().push(path);
                    continue;
                }
                *visits += 1;
                from = door.shape.center;
            }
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
                if !door.shape.in_range(ear, range * self.metre) {
                    continue;
                }
                self.ways[next].chains.push(chain);
                // Unknown and closed links still need their probes, but a
                // moving mark must not displace a known open approach.
                let waiting = closed || door.open.is_none_or(|open| open == 0.);
                queue.push(Reverse((waiting, length.to_bits(), next, chain)));
            }
        }
    }

    /// Mark the entire chain for the shared probes, including a door now closed.
    pub(super) fn want(&mut self, sound: Vec3) -> bool {
        let room = self.room(sound);
        let ways = &mut self.ways[room];
        if !ways.probes.is_empty() {
            if ways.chains.len() == 1 && !ways.sources.contains(&sound) {
                ways.sources.push(sound);
                self.active += ways.checks;
                if ways.ready {
                    self.ready += ways.checks;
                }
            }
            return true;
        }
        if self.physics && ways.chains.len() > 1 {
            ways.order();
        }
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        let mut first = ways.chains.iter().map(|way| (room, way));
        let mut active = 0;
        while let Some((mut end, way)) = first.next().or_else(|| pending.pop()) {
            // One leg between each pair of bends and one at either end.
            // A changed aperture can prove fully open in this very picture.
            // Leave a crossing for it until a partial set says otherwise.
            let mut checks = way.count as u32 + 1;
            let mut open = true;
            for &index in way.steps().iter().rev() {
                let door = &mut self.doors[index];
                open &= door.open != Some(0.);
                checks += u32::from(door.open.is_none_or(|open| open == 1.));
                door.wanted = true;
                if way.count == 1 && door.target.is_none() {
                    door.target = Some(sound);
                }
                ways.probes.push(index);
                // A deferred prefix needs its probes before the approach
                // checks, just like the first two through this doorway.
                if let Some(more) = self.later.get(&(index, end))
                    && seen.insert((index, end))
                {
                    pending.extend(more.iter().map(|way| (end, way)));
                }
                end = door.other(end);
            }
            self.approach = self.approach.max(checks);
            if open {
                active = active.max(checks);
            }
        }
        self.active += active;
        if ways.chains.len() == 1 {
            ways.sources.push(sound);
            ways.checks = active;
            ways.ready = ways.probes.iter().all(|&i| self.doors[i].open.is_some());
            if ways.ready {
                self.ready += active;
            }
        }
        !ways.probes.is_empty()
    }

    /// Enough for one complete approach to a marked sound in this picture.
    pub(super) fn approach(&self) -> u32 {
        self.approach
    }

    pub(super) fn limited(&self) -> bool {
        self.extra == 0
    }

    pub(super) fn measured(&self, sound: Vec3) -> bool {
        self.ways[self.room(sound)].measured == Some(true)
    }

    /// A gap search can find a seam at a closed panel. Do not give it
    /// full power through that same opening. A separate gap beside the
    /// mark is still a way through, as is a slit proved by refinement.
    pub(super) fn crosses_closed(&self, sound: Vec3, path: &Route) -> bool {
        let ways = &self.ways[self.room(sound)];
        ways.measured == Some(true)
            && ways.probes.iter().any(|&index| {
                let door = &self.doors[index];
                door.open == Some(0.) && path.points().windows(2).any(|leg| door.shape.crosses(leg[0], leg[1]))
            })
    }

    /// Give one way a complete turn. Between sweeps, and whenever the
    /// selected way cannot fit from cold, let the ordinary door cursor
    /// build up measurements that can survive until another picture.
    fn probe_chain(&mut self, sound: Vec3, turn: usize, left: u32, cold: bool) -> Option<(usize, Chain, u32)> {
        let room = self.room(sound);
        let choices = &self.ways[room].chains;
        if choices.is_empty() {
            return None;
        }
        // Count only real continuations. Inserting a slot for unfinished
        // probes would change both the index and the sweep whenever an
        // unrelated mark moved, possibly skipping the same entrance forever.
        let width = choices.len();
        let mut way = choices[turn % width];

        // A deferred entrance may be the only clear one. Vary the prefix
        // at each join on successive sweeps, building just one complete
        // candidate, even when there are many entrances and many exits.
        let mut sweep = turn / width;
        let mut end = room;
        let mut pos = way.count;
        while pos > 0 {
            pos -= 1;
            let index = way.doors[pos];
            if pos + 1 < way.count
                && let Some(others) = self.later.get(&(index, end))
            {
                // The room at the join already has every incoming prefix,
                // including the two that Dijkstra expanded. Keep all of
                // them in mark order when their distance ranking changes.
                let incoming = &mut self.ways[end];
                if incoming.probes.is_empty() {
                    incoming.order();
                }
                let mut prefixes = incoming
                    .chains
                    .iter()
                    .filter(|prefix| prefix.count < BENDS && prefix.steps().last() == Some(&index));
                let count = others.len() + 2;
                let prefix = prefixes.nth(sweep % count)?;
                sweep /= count;
                way = prefix.then(&self.doors, end, &way.steps()[pos + 1..])?;
                pos = prefix.count - 1;
            }
            end = self.doors[index].other(end);
        }

        let mut probes = 0;
        for &i in way.steps() {
            let door = &self.doors[i];
            match door.open {
                Some(0.) => return None,
                Some(_) => {}
                None => probes += 5 - u32::from(door.partial),
            }
        }
        if probes + way.count as u32 + 1 > left {
            return None;
        }
        self.warmup = cold && (width > 1 || !self.later.is_empty()) && turn % width == width - 1;
        Some((room, way, probes))
    }

    /// Leave room for the legs leading to and from openings, and for unmarked
    /// gaps. Under a very small allowance finish a first set one ray at a time.
    pub(super) fn allowance(&mut self, left: u32, picture: u64, owner: impl FnOnce() -> Option<(Vec3, usize)>) -> u32 {
        let wanted = self.doors.iter().filter(|door| door.wanted);
        let need = wanted.clone().count() as u32 * 5;
        if need == 0 || left == 0 {
            return 0;
        }
        let pending = wanted.filter(|door| door.open.is_none()).map(|door| 5 - u32::from(door.partial)).sum::<u32>();
        let missing = pending != 0;
        // When all the ways will fit once measured, a new aperture can
        // accumulate in the spare rays. Protect the old approaches while
        // it does. With competing chains or too few rays keep taking turns.
        if missing
            && self.ready > 0
            && self.active <= left
            && pending + self.active > left
            && self.later.is_empty()
            && self.ways.iter().all(|w| w.probes.is_empty() || w.chains.len() == 1)
        {
            let probes = pending.min((left / 4).max(5));
            if !self.doors.iter().any(|door| door.wanted && door.interrupted) {
                self.keep_proven = true;
                return probes.min(left - self.ready);
            }
            // A changing opening could lose a partial set every picture.
            // Finish a set and let the ordinary approach cursor rotate the
            // shortfall. Smaller budgets take turns below.
            if left >= 5 + self.approach {
                return probes.min(left - self.approach);
            }
        }
        // Changed apertures were invalidated before this pass. Renewing
        // unchanged ones must leave room to prove the moving approaches
        // to all the rooms in use. Voices at the same place share legs.
        let legs = self.approach.max(2);
        let legs = if !missing || pending + self.active <= left { legs.max(self.active) } else { legs };
        let full = need + legs <= left;
        // Select just one full way, before filtering out missing probes or
        // separating the two expanded entrances from the deferred ones.
        let cold = !full && missing;
        // The ordinary pass neither takes a voice's turn nor changes the
        // enumeration of its approaches.
        let ordinary = std::mem::take(&mut self.warmup) && cold;
        if self.physics
            && !ordinary
            && (cold || !self.later.is_empty())
            && let Some((sound, turn)) = owner()
            && let Some((room, way, probes)) = self.probe_chain(sound, turn, left, cold)
        {
            self.priority = Some((room, way));
            if cold {
                // An unknown bend may turn out to be on a measured point.
                // Finish its probes before counting unsampled crossings.
                return probes.max((left / 4).min(left.saturating_sub(legs)));
            }
        }
        if full {
            return need;
        }
        if need <= left && left.saturating_sub(legs) >= 5 {
            return need.min(left - legs);
        }
        let probes = if left <= 2 { left } else { (left / 4).max(if left >= 7 { 5 } else { 1 }).min(need) };
        if probes + legs <= left {
            return probes;
        }
        // A moving shutter may lose every partial set. When one complete
        // measurement would displace a complete approach, take turns.
        if missing {
            if !self.doors.iter().any(|door| door.wanted && door.open.is_some_and(|open| open > 0.)) {
                return probes;
            }
            self.probe_turn = !self.probe_turn;
            if self.probe_turn {
                return probes;
            }
        } else if self.active == 0 && left <= legs && picture.is_multiple_of(8) {
            // Spend the renewal turn together. A short approach on every
            // eighth picture could always cut off the same voice's way.
            return left;
        }
        probes.min(left.saturating_sub(legs))
    }

    /// A moving shutter or a crate covering the mark takes precedence over
    /// Opening.open. Stop even in the middle of a set if the last ray was spent.
    pub(super) fn measure(&mut self, ask: &Rays, picture: u64) {
        if !self.physics {
            return;
        }
        self.legs.picture = picture;
        self.legs.seen.retain(|_, (used, _)| picture.saturating_sub(*used) <= 2);
        let start = ask.remaining();
        let count = self.doors.len();
        let need = self.doors.iter().filter(|door| door.wanted).count() * 5;
        let every_picture = need <= start as usize;
        if !every_picture && let Some((_, priority)) = self.priority {
            let mut checks = priority.count as u32 + 1;
            for &index in priority.steps() {
                if self.doors[index].open.is_none() && !self.probe(index, ask, picture) {
                    return;
                }
                checks += u32::from(self.doors[index].open == Some(1.));
            }
            self.approach = checks;
        }
        // If a whole new measurement fits, start there. Renewals can use
        // the spare rays, including a partial set. With less than five keep
        // the cursor on the set already in progress.
        if !every_picture
            && ask.remaining() >= 5
            && let Some(index) = (0..count).map(|i| (self.next + i) % count).find(|&i| {
                let door = &self.doors[i];
                door.wanted && door.open.is_none()
            })
        {
            self.next = index;
        }
        for _ in 0..count {
            let door = &self.doors[self.next];
            if door.wanted && (every_picture || door.open.is_none() || picture.saturating_sub(door.asked) >= 3) {
                // A short tail isn't a turn for another missing aperture.
                // Leave it first in line even if it moves before next time.
                if door.open.is_none() && ask.remaining() < start && ask.remaining() < 5 - u32::from(door.partial) {
                    return;
                }
                if !self.probe(self.next, ask, picture) {
                    return;
                }
            }
            self.next = (self.next + 1) % count;
        }
    }

    fn probe(&mut self, index: usize, ask: &Rays, picture: u64) -> bool {
        let door = &mut self.doors[index];
        while door.partial < 5 {
            if door.partial == 3 && ask.remaining() > 0 {
                let ideal = door.target.map(|to| door.shape.between(self.ear, to));
                (door.panel, door.pending) = door.shape.cover(ask, ideal, door.free);
            }
            let p = door.shape.probe(door.partial, door.pending);
            let across = door.shape.normal * (0.3 * f64::from(ask.metre));
            let Ok(wall) = ask.try_wall_between(p - across, p + across) else { return false };
            door.free |= u8::from(wall.is_none()) << door.partial;
            door.partial += 1;
        }
        // A box only tells us where to look. Count the distance between
        // two clear crossings, never a blocked or untested candidate.
        let open = if let Some([a, b]) = door.pending
            && door.free & 0b11000 == 0b11000
        {
            (a.distance_to(b) / (2. * door.shape.x.length())).clamp(0., 1.) as f32
        } else {
            door.free.count_ones() as f32 / 5.
        };
        if door.open != Some(open) || door.clear != door.free || door.pair != door.pending {
            self.generation = self.generation.wrapping_add(1);
            door.audible = None;
        }
        door.pair = door.pending.take();
        door.clear = door.free;
        door.panel |= door.clear != 0b11111;
        door.open = Some(open);
        door.interrupted = false;
        door.asked = picture;
        door.free = 0;
        door.partial = 0;
        true
    }

    /// Invalidate just the probes and legs the changed solids could touch.
    /// A moving body elsewhere must not keep restarting a five-ray set.
    pub(super) fn invalidate(&mut self, changes: &[Aabb]) {
        self.legs.seen.retain(|(a, b, _), _| {
            let [a, b] = [*a, *b].map(|p| Vec3::from(p.map(f32::from_bits)));
            !changes.iter().any(|bounds| bounds.intersects_segment(a, b).is_some())
        });
        let current = self.next;
        let count = self.doors.len();
        for (i, door) in self.doors.iter_mut().enumerate() {
            let area = door.shape.bounds(self.metre);
            if let Some(ear) = door.audible
                && changes.iter().any(|bounds| bounds.intersects(area.expand(ear)))
            {
                door.audible = None;
            }
            if !changes.iter().any(|bounds| bounds.intersects(area)) {
                continue;
            }
            if i == current && door.partial > 0 {
                self.next = (i + 1) % count;
            }
            door.interrupted |= door.open.is_some() || door.partial > 0;
            door.partial = 0;
            door.free = 0;
            door.clear = 0;
            door.audible = None;
            if door.open.take().is_some() {
                self.generation = self.generation.wrapping_add(1);
            }
        }
    }

    /// Changes when a room, opening, transform or measured aperture changes.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Even an empty room can send an echo. Its entrance has to be reachable
    /// from the listener, just like the first opening on a source's route.
    pub(super) fn listen(&mut self, ask: &Rays, ear: Vec3) {
        if !self.physics {
            return;
        }
        // The largest room first, because that is the one to be heard, and there may be rays for only one.
        let from = self.room(ear);
        let doors = self.edges[from].iter().copied();
        let size = |i: usize| self.rooms.get(self.doors[i].other(from)).map_or(0., |room| room.volume);
        let open = doors.clone().filter(|&i| self.doors[i].open.is_some_and(|open| open > 0.));
        let largest = open.max_by(|&a, &b| size(a).total_cmp(&size(b)));
        for i in largest.into_iter().chain(doors) {
            let door = &mut self.doors[i];
            if door.audible == Some(ear) {
                continue;
            }
            let mut tried = 0;
            while let Some(point) = door.next_point(ear, &mut tried) {
                let (into, _) = door.shape.faces(point, ear, self.metre);
                let Ok(clear) = self.legs.clear(ask, ear, into, End::Ear) else { return };
                if clear {
                    door.audible = Some(ear);
                    break;
                }
            }
        }
    }

    /// The largest adjacent room behind an open door, for the directional echo.
    pub fn neighbor(&self, ear: Vec3) -> Option<Neighbor> {
        let from = self.room(ear);
        let candidates = self.edges.get(from)?.iter().filter_map(|&index| {
            let door = &self.doors[index];
            if self.physics && door.audible != Some(ear) {
                return None;
            }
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

    /// An aperture by itself proves nothing about the approach. A second
    /// partition can block the way even when every aperture probe was clear.
    /// On a partial opening, constrain the bend to an actual clear probe.
    fn checked(
        doors: &[Door],
        legs: &mut Legs,
        chain: &Chain,
        ask: &Rays,
        ideal: Route,
    ) -> Result<Option<Route>, Exhausted> {
        let mut line = ideal.line;
        let mut tried = [0u8; BENDS];
        for (i, &index) in chain.steps().iter().enumerate() {
            let door = &doors[index];
            if door.clear != 0b11111 || door.pair.is_some() {
                let Some(point) = door.next_point(ideal.line[i + 1], &mut tried[i]) else { return Ok(None) };
                line[i + 1] = point;
            }
        }
        loop {
            // Start at the source. Even a one-ray share can make progress
            // while the listener moves at the other end of the chain.
            let mut next = line[chain.count + 1];
            let mut blocked = None;
            for (i, &index) in chain.steps().iter().enumerate().rev() {
                let door = &doors[index];
                let shape = &door.shape;
                let point = line[i + 1];
                // The mathematical minimum is often exactly on the frame.
                // Keep the probes just inside it to avoid hitting that frame.
                let sampled = tried[i] != 0 || point == shape.center;
                let center = if sampled { point } else { point.lerp(shape.center, 0.001) };
                let (into, out) = shape.faces(center, line[i], ask.metre);
                let end = if i + 1 == chain.count { End::Source } else { End::Inside };
                if !sampled && !legs.clear(ask, into, out, End::Inside)?
                    || !legs.clear(ask, out, next, end)?
                    || i == 0 && !legs.clear(ask, line[0], into, End::Ear)?
                {
                    blocked = Some(i);
                    break;
                }
                next = into;
            }
            let Some(i) = blocked else { break };
            // Try other measured points before giving up on this chain.
            let door = &doors[chain.doors[i]];
            let Some(point) = door.next_point(ideal.line[i + 1], &mut tried[i]) else { return Ok(None) };
            line[i + 1] = point;
        }
        if line == ideal.line {
            return Ok(Some(ideal));
        }
        let route = Route::through(line[0], &line[1..=chain.count], line[chain.count + 1], ask.metre, ideal.open);
        Ok(route.map(|route| Route { via: ideal.via, ..route }))
    }

    /// A sliding panel can leave a slit beyond all five probes, or cover
    /// just the ideal crossing while all five still pass. Use spare checks
    /// to locate its edge at the ideal height. Keep the coarse result if
    /// any part of the new proof has to wait.
    pub(super) fn refine(
        &mut self,
        ask: &Rays,
        choice: &Choice,
        ear: Vec3,
        sound: Vec3,
        range: f32,
        path: &mut Option<Route>,
    ) {
        let chain = match choice.previous {
            [Some(chain), None] => chain,
            [None, None] => {
                let [only] = self.ways[self.room(sound)].chains.as_slice() else { return };
                if only.count != 1 || self.doors[only.doors[0]].open != Some(0.) {
                    return;
                }
                *only
            }
            _ => return,
        };
        let &[index] = chain.steps() else { return };
        let door = &self.doors[index];
        let shape = &door.shape;
        let ideal = shape.between(ear, sound);
        // Keep a proven crossing on the chosen opening. Another slit on
        // the opposite side of a post is not a continuation of this one.
        if door.pair.is_some() && door.clear & 0b11000 == 0b11000 && path.is_some()
            || !door.panel && path.as_ref().is_some_and(|way| way.line[1] == ideal)
        {
            return;
        }
        let sampled = path.as_ref().map(|way| way.line[1]);
        if let Ok(Some((point, open))) = shape.slit(ask, &mut self.legs, ear, ideal, sampled)
            && let Some(mut way) = Route::through(ear, &[point], sound, self.metre, open)
            && way.length <= range
        {
            let (into, out) = shape.faces(point, ear, ask.metre);
            if matches!(self.legs.clear(ask, out, sound, End::Source), Ok(true))
                && matches!(self.legs.clear(ask, ear, into, End::Ear), Ok(true))
            {
                way.via[0] = Some(door.entity);
                *path = Some(way);
                return;
            }
        }
        let Some(route) = path else { return };
        let mut point = route.line[1];
        if point == ideal {
            return;
        }
        let mut clear = |at: Vec3| -> Result<bool, Exhausted> {
            let (into, out) = shape.faces(at, ear, ask.metre);
            Ok(self.legs.clear(ask, into, out, End::Inside)?
                && self.legs.clear(ask, out, sound, End::Source)?
                && self.legs.clear(ask, ear, into, End::Ear)?)
        };
        // Start just inside the frame, as in the main approach check.
        let mut blocked = ideal.lerp(shape.center, 0.001);
        match clear(blocked) {
            Ok(true) => point = blocked,
            Err(_) => return,
            Ok(false) => {
                // Try the ideal height at the clear probe's horizontal
                // coordinate first, including on a skewed rectangle.
                if shape.y != Vec3::ZERO {
                    let across = shape.y.cross(shape.normal);
                    let aligned = ideal + shape.x * ((point - ideal).dot(across) / shape.x.dot(across));
                    if matches!(clear(aligned), Ok(true)) {
                        point = aligned;
                    }
                }
                for _ in 0..5 {
                    let mid = point.lerp(blocked, 0.5);
                    match clear(mid) {
                        Ok(true) => point = mid,
                        Ok(false) => blocked = mid,
                        Err(_) => break,
                    }
                }
            }
        }
        if let Some(better) = Route::through(ear, &[point], sound, self.metre, route.open)
            && better.length < route.length
        {
            *route = Route { via: route.via, ..better };
        }
    }

    /// The nearest points of successive boxes give a lower bound on the
    /// length, even if each segment uses a different part of the aperture.
    /// A prefix before a closed or unreachable suffix cannot help.
    fn first_possible_join(&self, way: &Chain, ear: Vec3, sound: Vec3, range: f32) -> usize {
        if way.count == 1 {
            return 0;
        }
        let (mut next, mut extent) = (sound, Vec3::ZERO);
        let mut length = 0.;
        for (pos, &index) in way.steps().iter().enumerate().rev() {
            let door = &self.doors[index];
            let shape = &door.shape;
            let half = shape.x.abs() + shape.y.abs();
            length += ((next - shape.center).abs() - extent - half).max(Vec3::ZERO).length();
            let approach = ((ear - shape.center).abs() - half).max(Vec3::ZERO).length();
            if door.open == Some(0.) || (length + approach) as f32 / self.metre > range.next_up() {
                return pos + 1;
            }
            (next, extent) = (shape.center, half);
        }
        0
    }

    /// Try other prefixes only when the shared continuation is possible.
    /// The key includes all later exits, even on a nested retry.
    fn resume(&self, mut room: usize, way: &Chain, prefix: usize, first: usize, more: &mut Alternatives) {
        if more.left == 0 {
            return;
        }
        let mut joins = [(0, 0, 0); BENDS];
        let mut count = 0;
        let mut suffix = Chain::default();
        for (pos, &index) in way.steps().iter().enumerate().skip(first).rev() {
            let door = &self.doors[index];
            suffix.doors[suffix.count] = index;
            suffix.count += 1;
            // Only expand the newly attached part, excluding the join itself.
            if pos + 1 < prefix
                && let Some(others) = self.later.get(&(index, room))
                && more.seen.insert(suffix)
            {
                joins[count] = (pos, room, others.len());
                count += 1;
            }
            room = door.other(room);
        }
        // Even if only one more attempt fits, each list gets to go first.
        // Rotate within a list after a full round of those first turns.
        for i in 0..count.min(more.left) {
            let (join, room, left) = joins[(more.sweep % count + i) % count];
            let next = (more.sweep / count) % left;
            more.pending.push_back(Deferred { way: *way, join, room, next, left });
        }
    }

    fn retry(&self, more: &mut Alternatives) -> Option<(Chain, usize)> {
        while more.left > 0 {
            let mut list = more.pending.pop_front()?;
            more.left -= 1; // Even a rejected join costs one attempt.
            let index = list.way.doors[list.join];
            let others = &self.later[&(index, list.room)];
            let other = others[list.next];
            let rest = &list.way.steps()[list.join + 1..];
            let joined = other.then(&self.doors, list.room, rest);
            if list.left > 1 {
                list.left -= 1;
                list.next = (list.next + 1) % others.len();
                more.pending.push_back(list);
            }
            if let Some(chain) = joined
                && self.priority.is_none_or(|(_, first)| chain != first)
                && other.steps().iter().all(|&i| self.doors[i].open.is_some())
            {
                return Some((chain, other.count));
            }
        }
        None
    }

    fn try_chain(
        &mut self,
        ask: &Rays,
        chain: Chain,
        ear: Vec3,
        sound: Vec3,
        range: f32,
    ) -> Result<Option<Route>, Exhausted> {
        let Some(ideal) = self.tighten(&chain, ear, sound).filter(|way| way.length <= range) else {
            return Ok(None);
        };
        if !self.physics {
            return Ok(Some(ideal));
        }
        let checked = Self::checked(&self.doors, &mut self.legs, &chain, ask, ideal)?.filter(|way| way.length <= range);
        if checked.is_some() {
            self.doors[chain.doors[0]].audible = Some(ear);
        }
        Ok(checked)
    }

    pub(super) fn for_voice(
        &mut self,
        ask: &Rays,
        allowance: u32,
        ear: Vec3,
        sound: Vec3,
        range: f32,
        choice: &mut Choice,
    ) -> Option<Route> {
        let room = self.room(sound);
        // A missing measurement is not a rejected approach. Filter once
        // per destination, not once per voice, after this picture's probes.
        let ways = self.ways.get_mut(room)?;
        let mut start = choice.next;
        if ways.measured.is_none() {
            let known = |&i: &usize| self.doors[i].open.is_some();
            let measured = ways.probes.iter().all(known);
            if !measured {
                ways.chains.retain(|chain| chain.steps().iter().all(known));
            }
            // Only the owner goes first. Its selected prefix can have
            // moved in or out of the two expanded by Dijkstra.
            if let Some((end, way)) = self.priority
                && end == room
                && way.steps().iter().all(known)
            {
                start = ways.chains.iter().position(|&other| other == way).unwrap_or_else(|| {
                    ways.chains.push(way);
                    ways.chains.len() - 1
                });
            }
            ways.measured = Some(measured);
        }
        let count = ways.chains.len();
        let limit = self.extra.min(EXTRA_PER_VOICE);
        let mut more = Alternatives { left: limit, sweep: choice.sweep, ..Alternatives::default() };
        let mut best = [None; 2];
        let mut tried = 0;
        let mut previous = choice.previous.into_iter().flatten();
        loop {
            // Give the selected approach first use of the rays. Then prove
            // the previous winners against the current geometry before a
            // long list of new prefixes can consume every retry.
            let (chain, prefix, primary) = if tried > 0
                && more.left > 0
                && !self.later.is_empty()
                && let Some(way) = previous.find(|way| {
                    *way != self.ways[room].chains[start % count]
                        && way.connects(&self.doors, self.room(ear), room)
                        && way.steps().iter().all(|&i| self.doors[i].open.is_some())
                }) {
                more.left -= 1;
                (way, way.count, None)
            } else if let Some((chain, prefix)) = self.retry(&mut more) {
                #[cfg(test)]
                {
                    self.retries += 1;
                }
                (chain, prefix, None)
            } else {
                if tried == count || tried > 0 && more.left == 0 {
                    break;
                }
                if tried > 0 {
                    more.left -= 1;
                }
                let index = (start + tried) % count;
                tried += 1;
                let chain = self.ways[room].chains[index];
                (chain, chain.count, Some(index))
            };
            #[cfg(test)]
            {
                self.attempts += 1;
            }
            if best.iter().flatten().any(|(other, _)| *other == chain) {
                continue;
            }
            let before = ask.remaining();
            let first = self.first_possible_join(&chain, ear, sound, range);
            let result = if first == 0 { self.try_chain(ask, chain, ear, sound, range) } else { Ok(None) };
            // A previous voice or an earlier entrance can leave just a
            // fraction of a turn. Keep the unfinished entrance in that
            // case. One that used the whole allowance must yield.
            if let Some(index) = primary
                && (!self.physics || before > 0)
                && (result.is_ok() || before == allowance)
            {
                choice.next = (index + 1) % count;
                if choice.next == 0 {
                    choice.sweep = choice.sweep.wrapping_add(1);
                }
            }
            let Ok(route) = result else { break };
            if let Some(route) = route {
                keep(&mut best, chain, route);
            }
            if self.physics && ask.remaining() == 0 {
                break;
            }
            // Centre distance orders the graph, but a wide opening can
            // yield a better tightened way even if both primaries pass.
            if !self.later.is_empty() {
                self.resume(room, &chain, prefix, first, &mut more);
            }
        }
        self.extra -= limit - more.left;

        // With no turn left, only exact cached checks can prove an old way.
        for chain in previous {
            if !best.iter().flatten().any(|(old, _)| *old == chain)
                && chain.connects(&self.doors, self.room(ear), room)
                && let Ok(Some(route)) = self.try_chain(&ask.share(0), chain, ear, sound, range)
            {
                keep(&mut best, chain, route);
            }
        }
        choice.previous = best.map(|entry| entry.map(|(chain, _)| chain));
        let (_, first) = best[0]?;
        Some(best[1].map_or(first, |(_, other)| first.together(other, self.metre)))
    }
}

impl Finder for Doors {
    fn routes(&mut self, ask: &Rays, ear: Vec3, sound: Vec3, range: f32) -> Option<Route> {
        let mut choice = std::mem::take(&mut self.single);
        let route = self.for_voice(ask, ask.remaining(), ear, sound, range, &mut choice);
        self.single = choice;
        route
    }
}

/// Keep equal ways in a stable order even when their turns rotate.
fn keep(best: &mut [Option<(Chain, Route)>; 2], mut chain: Chain, mut route: Route) {
    for slot in best {
        if slot.is_none_or(|(other, old)| (route.loss[0], route.length, chain) < (old.loss[0], old.length, other)) {
            let Some(old) = slot.replace((chain, route)) else { break };
            (chain, route) = old;
        }
    }
}

impl Door {
    fn sample(&self, index: u8) -> Vec3 {
        self.shape.probe(index, self.pair)
    }

    fn next_point(&self, ideal: Vec3, tried: &mut u8) -> Option<Vec3> {
        let mut nearest = None;
        let mut distance = f64::INFINITY;
        let remaining = self.clear & !*tried;
        let first = if self.pair.is_some() && remaining & 0b11000 != 0 { 3 } else { 0 };
        for i in first..5 {
            if remaining & (1 << i) != 0 {
                let point = self.sample(i);
                let cost = point.distance_to(ideal);
                if cost < distance {
                    nearest = Some((i, point));
                    distance = cost;
                }
            }
        }
        let (i, point) = nearest?;
        *tried |= 1 << i;
        Some(point)
    }

    fn other(&self, room: usize) -> usize {
        if self.rooms[0] == room { self.rooms[1] } else { self.rooms[0] }
    }
}

impl Rectangle {
    fn crosses(&self, a: Vec3, b: Vec3) -> bool {
        let da = (a - self.center).dot(self.normal);
        let db = (b - self.center).dot(self.normal);
        if da == db || da * db > 0. {
            return false;
        }
        let point = a.lerp(b, da / (da - db));
        self.width_at(point).abs() <= 1.
            && (self.y == Vec3::ZERO || (point - self.center).cross(self.x).length() <= self.y.cross(self.x).length())
    }

    /// Coordinate along the width, even when a parent skews the mark.
    fn width_at(&self, point: Vec3) -> f64 {
        let axis = if self.y == Vec3::ZERO { self.x } else { self.y.cross(self.normal) };
        (point - self.center).dot(axis) / self.x.dot(axis)
    }

    fn probe(&self, index: u8, pair: Option<[Vec3; 2]>) -> Vec3 {
        if let Some(points) = pair
            && index >= 3
        {
            return points[usize::from(index - 3)];
        }
        self.sample(index)
    }

    /// Clip the boxes to a line at the desired height. A lintel can overlap
    /// the mark without covering any of that line. Aim just inside the two
    /// ends of the widest interval, even if a corner probe already passed.
    fn cover(&self, ask: &Rays, ideal: Option<Vec3>, free: u8) -> (bool, Option<[Vec3; 2]>) {
        let across = self.normal.abs() * (0.3 * f64::from(ask.metre));
        let half = (self.x.abs() + self.y.abs()) * 0.999 + across;
        let point = ideal.unwrap_or(self.center);
        let middle = point - self.x * self.width_at(point);
        // A chain through multiple rooms has no single ideal approach yet.
        if ideal.is_none() && free == 0b111 {
            return (false, None);
        }
        let mut best = [-1., -1.];
        let panel =
            super::gaps_between(ask, Aabb::new(self.center - half, half * 2.), middle, self.x, across, |lo, hi| {
                if hi - lo > best[1] - best[0] {
                    best = [lo, hi];
                }
            });
        let [low, high] = best;
        let unit = f64::from(ask.metre) / self.x.length();
        // Adjacent box faces may differ by a few ulps. Do not shoot through
        // their rounding seam. Stay a fraction of a millimetre off each face.
        let pad = 0.00025 * unit;
        let pair = (high - low > 0.001 * unit).then(|| [low + pad, high - pad].map(|u| middle + self.x * u));
        (panel, pair)
    }

    /// Bracket each blocked edge from a clear point. The mark can include
    /// both jambs, so the only clear crossing may be an interior sample.
    fn slit(
        &self,
        ask: &Rays,
        legs: &mut Legs,
        ear: Vec3,
        ideal: Vec3,
        sampled: Option<Vec3>,
    ) -> Result<Option<(Vec3, f32)>, Exhausted> {
        let x = self.width_at(ideal);
        let middle = ideal - self.x * x;
        let point = |u: f64| middle + self.x * u;
        let mut clear = |u| {
            let (into, out) = self.faces(point(u), ear, ask.metre);
            legs.clear(ask, into, out, End::Inside)
        };
        let left = clear(-0.999)?;
        let right = clear(0.999)?;
        if left && right {
            return Ok(None);
        }
        let seed = if left {
            -0.999
        } else if right {
            0.999
        } else {
            let Some(sample) = sampled else { return Ok(None) };
            let at = self.width_at(sample).clamp(-0.999, 0.999);
            if !clear(at)? {
                return Ok(None);
            }
            at
        };
        let mut edge = |mut blocked: f64| -> Result<(f64, f64), Exhausted> {
            let mut free = seed;
            for _ in 0..8 {
                let mid = (free + blocked) * 0.5;
                if clear(mid)? {
                    free = mid;
                } else {
                    blocked = mid;
                }
            }
            Ok((free, (free + blocked) * 0.5))
        };
        let (start, low) = if left { (-0.999, -1.) } else { edge(-0.999)? };
        let (end, high) = if right { (0.999, 1.) } else { edge(0.999)? };
        let bend = x.clamp(start, end);
        let open = ((high - low) * 0.5) as f32;
        Ok(clear(bend)?.then(|| (point(bend), open)))
    }

    fn in_range(&self, ear: Vec3, reach: f32) -> bool {
        ear.distance_to(self.center) - (self.x.length() + self.y.length()) <= f64::from(reach)
    }

    fn bounds(&self, metre: f32) -> Aabb {
        let half = self.x.abs() + self.y.abs() + self.normal.abs() * (0.3 * f64::from(metre));
        Aabb::new(self.center - half, half * 2.)
    }

    fn faces(&self, point: Vec3, from: Vec3, metre: f32) -> (Vec3, Vec3) {
        let side = if (from - point).dot(self.normal) < 0. { -1. } else { 1. };
        let across = self.normal * (side * 0.3 * f64::from(metre));
        (point + across, point - across)
    }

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
