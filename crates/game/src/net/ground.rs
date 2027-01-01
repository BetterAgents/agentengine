//! Ground with [`Blocks`] in a room. The host remembers what each guest has of it and sends the difference, in order and
//! without loss. A guest lays its own guesses over that until the host has decided them.
use super::plan::{Local, Names};
use super::{NetId, Wire};
use crate::Blocks;
use agentengine_core::{Fault, Result, Tick, Vec3};
use agentengine_land::grid::{Cell, Cells, Heard, SIDE, Told};
use agentengine_net::stream::{FRAME, malformed};
use agentengine_reflect::state_hash;
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

pub(super) const GROUND: u8 = 16;
/// Bytes of a frame after which no further chunk begins. With one more, and all [`NAMES`], it still fits a [`FRAME`] if
/// nothing of it can be packed.
const RAW: usize = 24 * 1024;
/// Bytes that the names of all kinds of one ground can take.
const NAMES: usize = 16 * 1024;
/// So many chunks, of 8 kB each, does a host tell in all, and so many grounds. A guest takes twice as many, because what is
/// new can come before the end of something else.
const CHUNKS: usize = if cfg!(test) { 2048 } else { 32_768 };
const GROUNDS: usize = 2048;
/// Bytes for the names of all kinds that a guest takes in all.
const TEXT: usize = 8 << 20;
/// When the names of one ground take more than this, the guest forgets all names, and hears those in use again.
const OLD: usize = 256 * 1024;
/// Ticks after which what was sent has surely come, also over a slow link.
const ARRIVES: u64 = 20 * Tick::RATE as u64;
/// Packed bytes that a link gets in one tick while nothing else waits.
pub(super) const BUDGET: usize = 16 * 1024;
/// Metres around a player in which the ground has to be right before they walk ahead of the host.
const NEAR: f64 = 20.;
const FRAMES: usize = 4;
/// The host can be some ticks later with a hole than the guest, as one of its inputs was lost. A block that the host did not
/// lay goes at once, because its player can stand there.
const GRACE: u64 = 8;
/// So many ticks at most does ground wait for the motor that belongs to it.
const WAIT: u32 = 30;
/// A name that is longer stands for no ground in a room.
const NAME: usize = 200;
/// More cells in one guess are no guess any more.
const MOST: usize = 4096;

const BEGIN: u8 = 1;
const PATCH: u8 = 2;
const GONE: u8 = 3;
/// The names of the kinds of all grounds.
const FORGET: u8 = 4;

/// What the first byte of a frame says: that it is packed, and that it has something near or that a ground begins or ends.
/// Nobody has to wait with the motor for one that has not.
const PACKED: u8 = 1;
const IS_NEAR: u8 = 2;

/// The same ground on every computer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    /// An entity of the scenery.
    Name(Arc<str>),
    Root(NetId),
}
impl Wire for Key {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        match self {
            Self::Name(name) => {
                (name.len() as u8).write(out)?;
                out.extend(name.as_bytes());
                Ok(())
            }
            Self::Root(id) => {
                0u8.write(out)?;
                id.write(out)
            }
        }
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let long = u8::read(bytes)?;
        if long == 0 {
            return Ok(Self::Root(NetId::read(bytes)?));
        }
        let name = agentengine_net::take(bytes, long.into())?;
        Ok(Self::Name(std::str::from_utf8(name).map_err(|_| malformed())?.into()))
    }
}

/// What every guest begins with: the ground that `replica` makes.
#[derive(Default)]
pub(super) struct Starts {
    all: BTreeMap<Arc<str>, (Told, u64)>,
    /// `replica` has made it. Else nobody knows what a guest has.
    is_known: bool,
}

impl Starts {
    /// The scene has no ground.
    pub fn none() -> Self {
        Self { all: BTreeMap::new(), is_known: true }
    }
    /// `now` is the world of the host, whose chunks are kept where they are the same.
    pub fn new(begun: &World, now: &World) -> Self {
        let one = |(entity, blocks): (Entity, &Blocks)| {
            let name = name_of(begun, entity)?;
            let mut told = Told::of(&blocks.cells);
            if let Some(now) = now.find(name).and_then(|entity| now.get::<Blocks>(entity)) {
                told.lacks(&now.cells);
            }
            Some((name.into(), (told, state_hash(&blocks.cells))))
        };
        Self { all: begun.all::<Blocks>().filter_map(one).collect(), is_known: true }
    }
}

fn name_of(world: &World, entity: Entity) -> Option<&str> {
    world.name(entity).filter(|name| (1..=NAME).contains(&name.len()) && world.find(name) == Some(entity))
}

struct Own {
    number: u32,
    /// Nothing if only the guest has it still. It gets empty ground then.
    entity: Option<Entity>,
    told: Told,
    /// It has to be announced, with the hash of what the guest should have already.
    begins: Option<Option<u64>>,
    asked: bool,
    /// Chunks that were far away when they were sent, in which frame and when. The player can be there before them.
    under_way: VecDeque<(Cell, u32, Tick)>,
}

/// The eyes of the player in a ground, in blocks, and the metres of one.
struct Seen(Option<[f64; 3]>, f64);
impl Seen {
    fn new(world: &World, entity: Entity, blocks: &Blocks, at: Option<Vec3>) -> Self {
        let size = f64::from(blocks.size);
        let eye = at.map(|at| (world.global(entity).affine_inverse() * at / size).to_array().map(f64::from));
        Self(eye, size)
    }
    /// How many metres away a chunk is.
    fn far(&self, place: Cell) -> f64 {
        let Some(eye) = self.0 else { return f64::INFINITY };
        let low = place.map(|n| f64::from(n) * f64::from(SIDE));
        let away = |i: usize| eye[i] - eye[i].clamp(low[i], low[i] + f64::from(SIDE));
        (0..3).map(|i| away(i).powi(2)).sum::<f64>().sqrt() * self.1
    }
}

/// What one guest has of the ground.
#[derive(Default)]
pub(super) struct Telling {
    grounds: BTreeMap<Key, Own>,
    next: u32,
    seen: Option<u64>,
    /// How far away, which ground and which chunk, the nearest first.
    lacking: VecDeque<(f64, Key, Cell)>,
    /// The numbers of grounds that are no more.
    gone: Vec<u32>,
    /// Some ground cannot be told yet.
    waits: bool,
    warned: BTreeSet<Entity>,
    /// So many frames were sent, and so many up to the last one for which a motor has to wait.
    frames: u32,
    needed: u32,
}

/// Where a ground can come from.
pub(super) struct Known<'a> {
    /// All roots, and those that this guest sees.
    pub is_root: &'a dyn Fn(Entity) -> bool,
    pub names: &'a Names,
    /// It is in a cell of a map, which the guest loads as well.
    pub is_of_map: &'a dyn Fn(Entity) -> bool,
    pub starts: &'a Starts,
}

impl Telling {
    /// Compare the ground with what the guest has. Costs nothing if nothing has changed. `at` is where the player is.
    pub fn look(&mut self, world: &World, known: &Known, at: Option<Vec3>, faults: &mut Vec<Fault>) {
        let Known { is_root, names, is_of_map, starts } = *known;
        let version = world.version::<Blocks>();
        let is_first = self.seen.is_none() && !starts.all.is_empty();
        if self.seen.unwrap_or(0) == version && self.lacking.is_empty() && !self.waits && !is_first {
            return;
        }
        (self.seen, self.waits) = (Some(version), false);
        self.lacking.clear();
        let (mut here, mut chunks) = (BTreeSet::new(), 0);
        for (entity, blocks) in world.all::<Blocks>() {
            let mut warn = |cause: &str, fix: &str| {
                if self.warned.insert(entity) {
                    let label = world.label(entity);
                    let cause = format!("warning: guests do not see what happens to the `blocks` of {label}: {cause}");
                    faults.push(Fault::new(cause).fix(fix));
                }
            };
            let key = if let Some(id) = names.get(&entity) {
                Key::Root(*id)
            } else if is_root(entity) {
                // Nobody hears of a root that they do not see.
                self.waits = true;
                continue;
            } else if let Some(name) = name_of(world, entity)
                && !std::iter::successors(world.parent(entity), |one| world.parent(*one)).any(is_root)
            {
                if starts.is_known && !starts.all.contains_key(name) && !is_of_map(entity) {
                    warn("they came later", "put them into the scene, empty at first, or on a root that `network` has");
                    continue;
                }
                Key::Name(name.into())
            } else {
                warn(
                    "they have no name of their own",
                    "give them one in the scene, or put the `blocks` on the network root itself",
                );
                continue;
            };
            // Whatever comes now, the guest keeps what it has of it.
            here.insert(key.clone());
            // Most names are in use, so count those only if all together are too long.
            let is_long = blocks.cells.bytes_of_names() > NAMES;
            if is_long && blocks.cells.names().iter().map(|name| name.len()).sum::<usize>() > NAMES {
                warn("the names of their kinds are too long", "use at most 16 kB for the names of all kinds");
                continue;
            }
            let count = blocks.cells.chunks_in_all();
            if chunks + count > CHUNKS || here.len() > GROUNDS {
                warn(
                    "there are too many",
                    "use at most 2,048 grounds, and 32,768 chunks of 16 x 16 x 16 in all, as 1024 x 1024 x 128 blocks",
                );
                continue;
            }
            chunks += count;
            let own = Self::own(&mut self.grounds, &mut self.next, &key, starts);
            own.entity = Some(entity);
            let lacks = own.told.lacks(&blocks.cells);
            if !lacks.is_empty() {
                let seen = Seen::new(world, entity, blocks, at);
                self.lacking.extend(lacks.into_iter().map(|place| (seen.far(place), key.clone(), place)));
            }
        }
        // What the guest begins with can be gone already.
        for name in starts.all.keys() {
            Self::own(&mut self.grounds, &mut self.next, &Key::Name(name.clone()), starts);
        }
        let is_seen = |key: &Key| match key {
            Key::Name(name) => starts.all.contains_key(name),
            Key::Root(id) => names.values().any(|seen| seen == id),
        };
        for (_, own) in self.grounds.iter_mut().filter(|(key, _)| !here.contains(key) && is_seen(key)) {
            if own.entity.is_some() || matches!(own.begins, Some(Some(_))) {
                // The entity of the guest stays, and nobody can stand on it any more.
                (own.entity, own.told, own.begins) = (None, Told::default(), Some(None));
            }
        }
        let is_gone = |key: &Key| !here.contains(key) && !is_seen(key);
        self.gone.extend(self.grounds.extract_if(.., |key, _| is_gone(key)).map(|(_, own)| own.number));
        self.lacking.make_contiguous().sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    fn own<'a>(all: &'a mut BTreeMap<Key, Own>, next: &mut u32, key: &Key, starts: &Starts) -> &'a mut Own {
        all.entry(key.clone()).or_insert_with(|| {
            *next += 1;
            let known = if let Key::Name(name) = key { starts.all.get(name) } else { None };
            let (told, hash) = known.cloned().unzip();
            let told = told.unwrap_or_default();
            Own { number: *next, entity: None, told, begins: Some(hash), asked: false, under_way: VecDeque::new() }
        })
    }
    /// Whether something near the player was not sent yet.
    fn is_near(&self) -> bool {
        self.lacking.front().is_some_and(|(far, ..)| *far < NEAR)
    }
    /// For so many frames has the motor of this tick to wait. Nothing if the ground around the player was not even sent.
    pub fn needed(&mut self, world: &World, at: Option<Vec3>, now: Tick) -> Option<u32> {
        for own in self.grounds.values_mut().filter(|own| !own.under_way.is_empty()) {
            while own.under_way.pop_front_if(|(.., sent)| sent.0 + ARRIVES < now.0).is_some() {}
            let Some((entity, blocks)) = own.entity.and_then(|it| Some((it, world.get::<Blocks>(it)?))) else {
                continue;
            };
            let seen = Seen::new(world, entity, blocks, at);
            for (_, frame, _) in own.under_way.iter().filter(|(place, ..)| seen.far(*place) < NEAR) {
                if frame.wrapping_sub(self.needed) as i32 > 0 {
                    self.needed = *frame;
                }
            }
        }
        (!self.is_near()).then_some(self.needed)
    }
    /// The next frames for so many bytes of ground that is far away. What is near goes in any case if the link takes anything.
    pub fn frames(&mut self, world: &World, now: Tick, budget: usize, takes: bool) -> Result<Vec<Vec<u8>>> {
        let (mut out, mut used) = (Vec::new(), 0);
        if !takes {
            return Ok(out);
        }
        while out.len() < FRAMES && (used < budget || out.is_empty()) {
            let mut body = Vec::new();
            for number in self.gone.drain(..) {
                GONE.write(&mut body)?;
                number.write(&mut body)?;
            }
            for (key, own) in &mut self.grounds {
                if let Some(hash) = own.begins.take() {
                    BEGIN.write(&mut body)?;
                    own.number.write(&mut body)?;
                    hash.write(&mut body)?;
                    key.write(&mut body)?;
                }
            }
            let is_near = !body.is_empty() || self.is_near();
            if !self.lacking.is_empty() {
                let (most, all) = self.grounds.values().fold((0, 0), |(most, all), own| {
                    let bytes = own.told.bytes();
                    (bytes.max(most), all + bytes)
                });
                if most > OLD || all > TEXT / 2 {
                    FORGET.write(&mut body)?;
                    0u32.write(&mut body)?;
                    self.grounds.values_mut().for_each(|own| own.told.forget_names());
                }
            }
            while body.len() < RAW
                && let Some((_, key, place)) =
                    self.lacking.pop_front_if(|(far, ..)| if is_near { *far < NEAR } else { budget > 0 })
            {
                let Some(own) = self.grounds.get_mut(&key) else { continue };
                let Some(blocks) = own.entity.and_then(|entity| world.get::<Blocks>(entity)) else { continue };
                PATCH.write(&mut body)?;
                own.number.write(&mut body)?;
                own.told.write(&blocks.cells, place, &mut body);
                if !is_near {
                    own.under_way.push_back((place, self.frames.wrapping_add(1), now));
                }
            }
            if body.is_empty() {
                break;
            }
            let small = if body.len() > 128 { zstd::bulk::compress(&body, 1).ok() } else { None };
            let small = small.filter(|small| small.len() < body.len());
            let is_packed = if small.is_some() { PACKED } else { 0 };
            let mut frame = vec![GROUND, is_packed | if is_near { IS_NEAR } else { 0 }];
            frame.extend(small.unwrap_or(body));
            used += frame.len();
            self.frames = self.frames.wrapping_add(1);
            if is_near {
                self.needed = self.frames;
            }
            out.push(frame);
        }
        Ok(out)
    }
    /// The guest began with other ground, and asks for all of it. Once is enough for anybody.
    pub fn asks(&mut self, mut bytes: &[u8]) -> Result {
        let number = u32::read(&mut bytes)?;
        let own = self.grounds.values_mut().find(|own| own.number == number);
        // It can be gone by now.
        let Some(own) = own else { return if (1..=self.next).contains(&number) { Ok(()) } else { Err(malformed()) } };
        if !bytes.is_empty() || std::mem::replace(&mut own.asked, true) {
            return Err(malformed());
        }
        (own.told, own.begins, self.waits) = (Told::default(), Some(None), true);
        Ok(())
    }
}

/// What the last ground frames have brought, and what this guest makes of it.
struct Ground {
    key: Key,
    /// Where it was shown last.
    entity: Option<Entity>,
    truth: Cells,
    heard: Heard,
    /// The host tells nothing more of it.
    is_gone: bool,
    /// It has asked for all of it, and what comes until then belongs to another beginning.
    waits: bool,
}

/// Cells that the own player has changed ahead of the host.
struct Guess {
    tick: Tick,
    ground: u32,
    cells: Vec<(Cell, Option<String>)>,
}

/// The ground of a guest.
#[derive(Default)]
pub(super) struct Grounds {
    all: BTreeMap<u32, Ground>,
    /// Frames that wait for the motor of their tick.
    queue: VecDeque<Vec<u8>>,
    applied: u32,
    waited: u32,
    guesses: Vec<Guess>,
    /// Another number after each change, and that of what the world shows.
    version: u64,
    shown: u64,
    /// Some ground has come or gone since the last [`is_other`](Self::is_other).
    is_other: bool,
    /// For the host.
    pub out: Vec<Vec<u8>>,
}

impl Grounds {
    pub fn receive(&mut self, bytes: &[u8]) {
        self.queue.push_back(bytes.to_vec());
    }
    /// So many frames have come.
    pub fn received(&self) -> u32 {
        self.applied.wrapping_add(self.queue.len() as u32)
    }
    /// Whether the host still takes this ground for another one than it is. Nobody walks on that ahead of the host.
    pub fn is_asked(&self) -> bool {
        self.all.values().any(|ground| ground.waits)
    }
    /// Once in each tick in which no motor has come for what waits. Whether it has waited long enough.
    pub fn is_late(&mut self) -> bool {
        self.waited = if self.queue.iter().all(|frame| is_far(frame)) { 0 } else { self.waited + 1 };
        self.waited > WAIT || self.queue.len() > 2 * FRAMES * super::motion::SOON
    }
    /// Take the frames up to this one, and those after it for which nobody has to wait. Answers whether any was near.
    pub fn apply(&mut self, until: Option<u32>, world: &World, local: &Local) -> Result<bool> {
        let (mut some, mut is_near) = (false, false);
        // The count begins again after 2^32 frames.
        let is_due = |applied: u32| until.is_some_and(|until| until.wrapping_sub(applied) as i32 > 0);
        while let Some(frame) = self.queue.pop_front_if(|frame| is_due(self.applied) || is_far(frame)) {
            self.applied = self.applied.wrapping_add(1);
            is_near |= !is_far(&frame);
            self.read(&frame, world, local)?;
            some = true;
        }
        self.version += u64::from(some);
        if is_near {
            self.waited = 0;
        }
        Ok(is_near)
    }
    /// This game has no world for it.
    pub fn leave_out(&mut self) {
        self.applied = self.received();
        self.queue.clear();
    }
    fn read(&mut self, mut frame: &[u8], world: &World, local: &Local) -> Result {
        let how = u8::read(&mut frame)?;
        if how > PACKED | IS_NEAR {
            return Err(malformed());
        }
        let body;
        let mut bytes = if how & PACKED != 0 {
            body = zstd::bulk::decompress(frame, 2 * FRAME).map_err(|_| malformed())?;
            &body[..]
        } else {
            frame
        };
        let bytes = &mut bytes;
        while !bytes.is_empty() {
            let (what, number) = (u8::read(bytes)?, u32::read(bytes)?);
            match what {
                BEGIN => {
                    let hash = Option::<u64>::read(bytes)?;
                    let key = Key::read(bytes)?;
                    let own = find(&key, world, local).and_then(|entity| world.get::<Blocks>(entity));
                    let truth = match (hash, own) {
                        (Some(hash), Some(own)) if state_hash(&own.cells) == hash => Some(own.cells.clone()),
                        _ => None,
                    };
                    let waits = hash.is_some() && truth.is_none();
                    if waits {
                        let mut question = vec![GROUND];
                        number.write(&mut question)?;
                        self.out.push(question);
                    }
                    let (truth, heard) = (truth.unwrap_or_default(), Heard::default());
                    let ground = Ground { key, entity: None, truth, heard, is_gone: false, waits };
                    self.all.insert(number, ground);
                    if self.all.len() > 2 * GROUNDS {
                        return Err(too_much());
                    }
                }
                PATCH => {
                    let ground = self.all.get_mut(&number).ok_or_else(malformed)?;
                    if ground.waits {
                        ground.heard.read(&mut Cells::default(), bytes)?;
                    } else {
                        ground.heard.read(&mut ground.truth, bytes)?;
                    }
                    let sum = |of: fn(&Ground) -> usize| self.all.values().map(of).sum::<usize>();
                    if sum(|one| one.truth.chunks_in_all()) > 2 * CHUNKS || sum(|one| one.heard.bytes()) > TEXT {
                        return Err(too_much());
                    }
                }
                GONE => {
                    // Who stands on it falls, also if the guest has the entity still.
                    // The host can have lost it before it told of it.
                    if let Some(ground) = self.all.get_mut(&number) {
                        (ground.truth, ground.heard) = (Cells::default(), Heard::default());
                        (ground.is_gone, ground.waits) = (true, false);
                    }
                }
                FORGET => self.all.values_mut().for_each(|ground| ground.heard = Heard::default()),
                _ => return Err(malformed()),
            }
        }
        Ok(())
    }
    /// The host has decided this tick. Answers whether a guess has come to its end.
    pub fn decided(&mut self, tick: Tick) -> bool {
        let (all, mut some) = (&self.all, false);
        // Of two guesses about one cell only the later one can still come true.
        let mut later = BTreeSet::new();
        for guess in self.guesses.iter_mut().rev().filter(|guess| guess.tick <= tick) {
            let truth = all.get(&guess.ground).map(|ground| &ground.truth);
            let before = guess.cells.len();
            guess.cells.retain(|(cell, kind)| {
                let is_last = later.insert((guess.ground, *cell));
                let is_open = truth.is_some_and(|truth| truth.get(*cell) != kind.as_deref());
                is_last && is_open && kind.is_none() && guess.tick.0 + GRACE > tick.0
            });
            some |= guess.cells.len() != before;
        }
        self.guesses.retain(|guess| !guess.cells.is_empty());
        self.version += u64::from(some);
        some
    }
    /// Nobody walks ahead of the host any more.
    pub fn forget_guesses(&mut self) {
        self.version += u64::from(!self.guesses.is_empty());
        self.guesses.clear();
    }
    /// Lay the ground into the world of the guest, and find it there again if it has come back.
    pub fn show(&mut self, world: &mut World, local: &Local) {
        let mut is_other = false;
        for number in self.all.keys().copied().collect::<Vec<_>>() {
            let ground = &self.all[&number];
            let entity = find(&ground.key, world, local).filter(|entity| world.has::<Blocks>(*entity));
            let is_new = entity != ground.entity;
            let ends = ground.is_gone;
            // What the guest began with is better than nothing until the host has told its own.
            let is_changed = (is_new || self.shown != self.version) && !ground.waits;
            if let Some(entity) = entity.filter(|_| is_changed) {
                let cells = self.at(number, Tick(u64::MAX));
                world.get_mut::<Blocks>(entity).into_iter().for_each(|blocks| blocks.cells = cells.clone());
            }
            self.all.get_mut(&number).expect("it was just there").entity = entity;
            is_other |= is_new || ends;
        }
        self.all.retain(|_, ground| !ground.is_gone);
        self.version += u64::from(is_other);
        self.shown = self.version;
        self.is_other |= is_other;
    }
    /// Whether a scene that was made before has other ground than this. It is asked once.
    pub fn is_other(&mut self) -> bool {
        std::mem::take(&mut self.is_other)
    }
    fn at(&self, number: u32, tick: Tick) -> Cells {
        let mut cells = self.all[&number].truth.clone();
        for guess in self.guesses.iter().filter(|guess| guess.ground == number && guess.tick <= tick) {
            for (cell, kind) in &guess.cells {
                match kind {
                    Some(kind) => cells.set(*cell, kind),
                    None => drop(cells.clear(*cell)),
                }
            }
        }
        cells
    }
    /// Two ticks with the same number have the same ground.
    pub fn state_at(&self, tick: Tick) -> (u64, usize) {
        (self.version, self.guesses.iter().filter(|guess| guess.tick <= tick).count())
    }
    /// The ground as it is in the step of a tick, without guesses that come later.
    pub fn lay(&self, world: &mut World, tick: Tick) {
        for (number, ground) in self.all.iter().filter(|(_, ground)| !ground.waits) {
            if let Some(blocks) = ground.entity.and_then(|entity| world.get_mut::<Blocks>(entity)) {
                blocks.cells = self.at(*number, tick);
            }
        }
    }
    /// Let the rule of the game change blocks, and keep what it has changed as a guess.
    pub fn guess<G>(
        &mut self,
        game: &mut G,
        tick: Tick,
        world: fn(&mut G) -> Option<&mut World>,
        act: impl FnOnce(&mut G),
    ) {
        let Some(own) = world(game) else { return };
        let (version, before) = (own.version::<Blocks>(), own.all::<Blocks>().map(|(e, one)| (e, one.cells.clone())));
        let before: Vec<_> = before.collect();
        act(game);
        let Some(own) = world(game).filter(|own| own.version::<Blocks>() != version) else { return };
        for (entity, old) in before {
            let Some(blocks) = own.get::<Blocks>(entity) else { continue };
            let cells = blocks.cells.changes_since(&old);
            if cells.is_empty() {
                continue;
            }
            let known = self.all.iter().find(|(_, ground)| ground.entity == Some(entity) && !ground.waits);
            let Some((&ground, _)) = known.filter(|_| cells.len() <= MOST) else {
                // Nobody would put it right.
                own.get_mut::<Blocks>(entity).into_iter().for_each(|blocks| blocks.cells = old.clone());
                continue;
            };
            self.guesses.push(Guess { tick, ground, cells });
            // The world has it already.
            let is_shown = self.shown == self.version;
            self.version += 1;
            if is_shown {
                self.shown = self.version;
            }
        }
    }
}

/// Nobody has to wait for this frame.
fn is_far(frame: &[u8]) -> bool {
    frame.first().is_none_or(|how| how & IS_NEAR == 0)
}

fn too_much() -> Fault {
    Fault::new("the host has more ground of blocks than a guest can take")
        .fix("use at most 32,768 chunks of 16 x 16 x 16")
}

fn find(key: &Key, world: &World, local: &Local) -> Option<Entity> {
    match key {
        Key::Name(name) => world.find(name),
        Key::Root(id) => local.get(id).copied(),
    }
}
