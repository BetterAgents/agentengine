//! The land of a world: which terrains there are, how high they are somewhere, and what grows on them.
mod cache;
use crate::field::{Field, Placed, Spot, problem};
use crate::plants::Block;
use crate::scatter::{
    Clearing, Floor, Grass, Limits, MOST_SQUARES, MOST_THINGS, Rules, Scatter, Thing, Zone, cover, expected, places,
    squares,
};
use crate::shape::Picture;
use crate::terrain::{Stamp, Terrain};
use crate::tile::{Grid, Sources};
use crate::{TerrainLook, TerrainTile};
use agentengine_core::math::real;
use agentengine_core::{Fault, Result, Transform3D, Vec2, Vec3};
use agentengine_reflect::{Component, Reflect, StateHash, closest};
use agentengine_world::{Entity, Transform, World};
use cache::Kept;
use std::sync::Arc;

thread_local! {
    static PREPARING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A cell worker already runs in parallel with the other cells. Taking
/// another worker's job while building a shared field can make the thread
/// wait for its own cache entry. Use parallel rows for standalone land.
pub(crate) fn rows<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    if PREPARING.get() { items.iter().map(f).collect() } else { agentengine_core::jobs::map(items, f) }
}

struct Preparing(bool);
impl Drop for Preparing {
    fn drop(&mut self) {
        PREPARING.set(self.0);
    }
}

/// What the land needs from the rest of a game.
pub trait Around {
    /// The heights of a picture below `assets`, and a number that changes with them.
    fn picture(&self, file: &str) -> Option<(Arc<Picture>, u64)>;
    /// The level top of an entity that is not a terrain: its size along x and z, and how high it is.
    fn top(&self, world: &World, entity: Entity) -> Option<(Vec2, f32)>;
}

/// One terrain in the world.
#[derive(Clone, Debug)]
pub struct Ground {
    pub entity: Entity,
    pub place: Transform3D,
    pub field: Arc<Field>,
    /// Another number is another land.
    pub hash: u64,
    pub solid: bool,
    pub(crate) back: Transform3D,
}

impl Ground {
    /// Convert a local spot to the world, keeping the identity of its terrain.
    pub(crate) fn standing(&self, x: f32, z: f32, spot: Spot) -> Standing {
        let at = self.place * Vec3::new(x, spot.height, z);
        let normal = (self.back.basis.transposed() * spot.normal).normalized();
        Standing { entity: self.entity, at, normal, paint: spot.paint }
    }
}

/// The ground at some place of the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Standing {
    pub entity: Entity,
    pub at: Vec3,
    pub normal: Vec3,
    /// How much of the colors `path`, `shore`, `cliff` and `peak` was painted there, from 0 to 1.
    pub paint: [f32; 4],
}

impl Standing {
    /// 0 is level, 90 is a wall.
    pub fn slope(&self) -> f32 {
        real::acosf(self.normal.y).to_degrees()
    }
}

/// All terrains of a world.
#[derive(Clone, Debug, Default)]
pub struct Grounds(pub Vec<Ground>);

impl Grounds {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The ground above or below a place. Of several the highest. `None` beside all land.
    pub fn at(&self, at: Vec3) -> Option<Standing> {
        let mut best: Option<Standing> = None;
        for ground in &self.0 {
            let within = ground.back * at;
            let Some(Spot { height, normal, paint }) = ground.field.spot(within.x.into(), within.z.into()) else {
                continue;
            };
            let there = ground.place * Vec3::new(within.x, height, within.z);
            if best.is_none_or(|best| best.at.y < there.y) {
                let normal = ground.back.basis.transposed() * normal;
                best = Some(Standing { entity: ground.entity, at: there, normal: normal.normalized(), paint });
            }
        }
        best
    }
    pub fn of(&self, entity: Entity) -> Option<&Ground> {
        self.0.iter().find(|ground| ground.entity == entity)
    }
}

/// What a scatter or a meadow has grown.
#[derive(Clone, Debug)]
pub struct Grown<T> {
    /// Of the ground that it stands on.
    pub place: Transform3D,
    /// Distinguishes tiles that share identical height data.
    pub terrain: Option<Entity>,
    pub ground: Option<Arc<Field>>,
    pub size: Vec2,
    pub hash: u64,
    pub what: Arc<T>,
}

/// Density in rows from north to south. A habitat uses up to four samples per metre along each axis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cover {
    pub columns: u32,
    pub bytes: Vec<u8>,
    /// A second byte per sample when the habitat has a bank, empty otherwise. 255 is fully wet.
    pub moisture: Vec<u8>,
}

/// The land made by a worker. Keeping this value holds the results even if
/// the cache evicts an older input. Cloning shares the fields and growth.
#[derive(Clone, Debug, Default)]
pub struct Prepared {
    pub grounds: Grounds,
    pub things: Vec<(Entity, Grown<Vec<Thing>>)>,
    pub covers: Vec<(Entity, Grown<Cover>)>,
}

/// Remembers land by input across clones, including clones on worker threads.
/// Eviction has no effect on the fields or growth already in use.
#[derive(Clone, Default)]
pub struct Store {
    bases: Kept<Result<Arc<Field>>>,
    fields: Kept<Result<Arc<Field>>>,
    things: Kept<Arc<Vec<Thing>>>,
    covers: Kept<Arc<Cover>>,
}

fn part_of(item: &dyn Reflect, more: &[u64]) -> u64 {
    let mut hash = StateHash::new();
    item.hash_state(&mut hash);
    more.iter().for_each(|word| hash.word(*word));
    hash.finish()
}

impl Store {
    /// Use when parallel workers query overlapping regions, for example
    /// a tile and its parent. Keep each field's rows on its current worker
    /// so that a nested task cannot wait for the same field it interrupted.
    pub fn on_worker<T>(work: impl FnOnce() -> T) -> T {
        let _scope = Preparing(PREPARING.replace(true));
        work()
    }

    /// The terrains as they are now, with all stamps. See [Self::problems] for diagnostics.
    pub fn grounds(&mut self, world: &World, around: &dyn Around) -> Grounds {
        self.gather(world, around, &|_| true, None)
    }

    /// Make all fields, scatter and grass on a clone of the same store that
    /// will be queried later. The world and its entities are never changed.
    pub fn prepare(&mut self, world: &World, around: &dyn Around) -> Result<Prepared> {
        self.selected(world, around, &|_| true)
    }

    /// As [Self::prepare], building only the listed entities. Include the
    /// terrain that each needs as a floor. Stamps (also the inline stamps of
    /// adjacent tiles) and clearings still come from the entire snapshot.
    pub fn prepare_for(&mut self, world: &World, around: &dyn Around, entities: &[Entity]) -> Result<Prepared> {
        if entities.is_empty()
            || (world.first::<Terrain>().is_none()
                && world.first::<TerrainTile>().is_none()
                && world.first::<Scatter>().is_none()
                && world.first::<Grass>().is_none())
        {
            return Ok(Prepared::default());
        }
        let mut ordered = entities.to_vec();
        ordered.sort_unstable();
        self.selected(world, around, &|entity| ordered.binary_search(&entity).is_ok())
    }

    fn selected(&mut self, world: &World, around: &dyn Around, include: &dyn Fn(Entity) -> bool) -> Result<Prepared> {
        let _scope = Preparing(PREPARING.replace(true));
        let mut faults = Vec::new();
        let grounds = self.gather(world, around, include, Some(&mut faults));
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        let floor = |entity| {
            Fault::new(format!("{} has no ground to grow on", world.label(entity)))
                .fix("include its terrain, put it on a plane or box, or give it a radius")
        };
        let mut made = Prepared { grounds, ..Prepared::default() };
        for (entity, _) in world.all::<Scatter>().filter(|(e, _)| include(*e)) {
            let grown = self.things(world, entity, &made.grounds, around).ok_or_else(|| floor(entity))?;
            made.things.push((entity, grown));
        }
        for (entity, _) in world.all::<Grass>().filter(|(e, _)| include(*e)) {
            let grown = self.cover(world, entity, &made.grounds, around).ok_or_else(|| floor(entity))?;
            made.covers.push((entity, grown));
        }
        Ok(made)
    }

    fn gather(
        &self,
        world: &World,
        around: &dyn Around,
        include: &dyn Fn(Entity) -> bool,
        mut faults: Option<&mut Vec<Fault>>,
    ) -> Grounds {
        let tiled = world.first::<TerrainTile>().is_some();
        if tiled && let Some(faults) = &mut faults {
            for (entity, _) in world.all::<TerrainTile>() {
                if include(entity) && !world.has::<Terrain>(entity) {
                    let fault = Fault::new(format!("{} has terrain_tile without terrain", world.label(entity)));
                    faults.push(fault.fix("add terrain to this entity or remove terrain_tile"));
                }
            }
        }
        if world.first::<Terrain>().is_none() {
            return Grounds::default();
        }
        let mut sources = None;
        let mut stamps = None;
        let mut all = Vec::new();
        for (entity, land) in world.all::<Terrain>().filter(|(e, _)| include(*e)) {
            let place = world.global(entity);
            let tile = tiled.then(|| world.get::<TerrainTile>(entity)).flatten();
            if tile.is_none() && (!place.is_finite() || place.basis.determinant().abs() < 1e-9) {
                continue;
            }
            let back = place.affine_inverse();
            let picture = land.picture.as_deref().and_then(|file| around.picture(file));
            let bare = Terrain { stamps: Vec::new(), solid: true, ..land.clone() };
            let base = part_of(&bare, &[picture.as_ref().map_or(0, |(_, hash)| *hash)]);
            let image = picture.as_ref().map(|(picture, _)| &**picture);
            let made = if let Some(&tile) = tile {
                let sources = sources.get_or_insert_with(|| Sources::new(world));
                Grid::new(land, tile, place).and_then(|grid| {
                    let placed = sources.as_ref().map_err(Clone::clone)?.for_grid(grid, land);
                    let mut hash = StateHash::new();
                    hash.bytes(b"terrain_tile");
                    hash.word(base);
                    tile.hash_state(&mut hash);
                    place.origin.hash_state(&mut hash);
                    if let Some(picture) = image {
                        hash.word(picture.columns as u64);
                        hash.word(picture.values.len() as u64);
                    }
                    placed.hash_state(&mut hash);
                    let hash = hash.finish();
                    let field = self.fields.get(hash, || grid.field(land, image, &placed).map(Arc::new))?;
                    Ok((hash, field))
                })
            } else {
                if faults.is_some()
                    && let Some(fault) = problem(land)
                {
                    Err(fault)
                } else {
                    let stamps = stamps.get_or_insert_with(|| {
                        let mut all: Vec<_> =
                            world.with_margin::<Stamp>().map(|(w, id, stamp)| (id, w.global(id), stamp)).collect();
                        if world.has_margin() {
                            all.sort_by_key(|(id, _, _)| *id);
                        }
                        all.into_iter().map(|(_, at, stamp)| (at, stamp)).collect::<Vec<_>>()
                    });
                    self.ordinary(land, base, back, image, stamps)
                }
            };
            match made {
                Ok((hash, field)) => all.push(Ground { entity, place, field, hash, solid: land.solid, back }),
                Err(fault) => {
                    if let Some(faults) = &mut faults {
                        let cause = format!("`{}`: {}", world.label(entity), fault.cause);
                        faults.push(Fault { cause, ..fault });
                    }
                }
            }
        }
        Grounds(all)
    }

    fn ordinary(
        &self,
        land: &Terrain,
        base: u64,
        back: Transform3D,
        picture: Option<&Picture>,
        stamps: &[(Transform3D, &Stamp)],
    ) -> Result<(u64, Arc<Field>)> {
        let mut placed: Vec<Placed> = land.stamps.iter().cloned().map(Placed::still).collect();
        for (of, stamp) in stamps {
            let within = back * *of;
            let far = real::hypot(land.size.x.into(), land.size.y.into()) + 200.;
            if !within.is_finite() || real::hypot(within.origin.x.into(), within.origin.z.into()) > far {
                continue;
            }
            let along = within.basis * Vec3::RIGHT;
            let length = real::hypot(along.x.into(), along.z.into()).max(1e-9);
            placed.push(Placed {
                stamp: (*stamp).clone(),
                at: [within.origin.x.into(), within.origin.z.into()],
                turn: [f64::from(along.x) / length, -f64::from(along.z) / length],
                height: within.origin.y.into(),
            });
        }
        let mut hash = StateHash::new();
        hash.word(base);
        placed.iter().for_each(|one| one.hash_state(&mut hash));
        let hash = hash.finish();
        let field = self.fields.get(hash, || {
            let make = || Field::new(land, picture).map(Arc::new);
            if placed.is_empty() {
                return make();
            }
            let base = self.bases.get(base, make)?;
            let mut field = Field::clone(&base);
            field.stamp(&placed);
            Ok(Arc::new(field))
        })?;
        Ok((hash, field))
    }

    /// What this entity stands on: its own terrain or top, that of who carries it, or the terrain below it.
    fn floor<'a>(
        &self,
        world: &World,
        entity: Entity,
        grounds: &'a Grounds,
        around: &dyn Around,
        reaches: Option<Vec2>,
    ) -> Option<(Transform3D, Option<&'a Ground>, Vec2)> {
        let of = |ground: &'a Ground| (ground.place, Some(ground), ground.field.size);
        let mut next = Some(entity);
        while let Some(one) = next {
            if let Some(ground) = grounds.of(one) {
                return Some(of(ground));
            }
            if let Some((size, high)) = around.top(world, one) {
                return Some((world.global(one).translated_local(Vec3::UP * f64::from(high)), None, size));
            }
            next = world.parent(one);
        }
        let own = world.global(entity);
        if let Some(standing) = grounds.at(own.origin) {
            return grounds.of(standing.entity).map(of);
        }
        reaches.map(|size| (own, None, size))
    }

    fn zone(world: &World, entity: Entity, place: Transform3D, radius: f64, size: Option<Vec2>, soft: f64) -> Zone {
        let own = world.global(entity);
        let to = own.affine_inverse() * place;
        let middle = place.affine_inverse() * own.origin;
        let flat = |v: Vec3| [f64::from(v.x), f64::from(v.z)];
        let half = size.map(|size| [f64::from(size.x) / 2., f64::from(size.y) / 2.]);
        let scale = f64::from(own.basis.get_scale().x.max(own.basis.get_scale().z))
            / f64::from(place.basis.get_scale().x.max(1e-6));
        Zone {
            to: [flat(to.basis * Vec3::RIGHT), flat(to.basis * Vec3::new(0., 0., 1.)), flat(to.origin)],
            middle: flat(middle),
            reach: half.map_or(radius, |[x, z]| real::hypot(x, z)) * scale,
            radius,
            half,
            soft,
        }
    }

    fn grow<T>(
        &self,
        world: &World,
        entity: Entity,
        grounds: &Grounds,
        around: &dyn Around,
        item: &dyn Reflect,
        (radius, area, limits, seed): (Option<f32>, Option<Vec2>, &Limits, u32),
        make: impl FnOnce(&Rules, u64) -> Arc<T>,
    ) -> Option<Grown<T>> {
        let reaches = area.or(radius.map(|radius| Vec2::splat(radius * 2.)));
        let (place, ground, size) = self.floor(world, entity, grounds, around, reaches)?;
        if !place.is_finite() || place.basis.determinant().abs() < 1e-9 {
            return None;
        }
        let zone = reaches.map(|_| {
            let radius = f64::from(radius.unwrap_or(0.));
            Self::zone(world, entity, place, radius, area, radius.min(6.) * 0.25)
        });
        let name = world.name(entity).unwrap_or_default();
        let tiled = world.has_margin() || ground.is_some_and(|g| g.field.tile.is_some());
        let mut clearings: Vec<Zone> = world
            .with_margin::<Clearing>()
            .filter(|(_, _, one)| one.of.is_empty() || one.of.iter().any(|of| of == name))
            .map(|(w, there, one)| Self::zone(w, there, place, one.radius.into(), one.size, one.soft.into()))
            .filter(|zone| !tiled || zone.reaches(size))
            .collect();
        let mut words = vec![ground.map_or(0, |g| g.hash), u64::from(size.x.to_bits()), size.y.to_bits().into()];
        if tiled {
            // A zone and a clearing can have the same shape but opposite effects.
            words.push(u64::from(zone.is_some()));
            // A clearing can only remove candidates. Its entity slot is immaterial.
            clearings.sort_unstable_by_key(|zone| {
                (
                    zone.to.map(|pair| pair.map(f64::to_bits)),
                    zone.half.map(|pair| pair.map(f64::to_bits)),
                    zone.radius.to_bits(),
                    zone.soft.to_bits(),
                    zone.middle.map(f64::to_bits),
                    zone.reach.to_bits(),
                )
            });
        }
        for zone in zone.iter().chain(&clearings) {
            let half = zone.half.unwrap_or([-1.; 2]);
            let numbers = zone.to.iter().flatten().chain(&half).chain([&zone.radius, &zone.soft]);
            words.extend(numbers.map(|v| v.to_bits()));
            if tiled {
                words.extend(zone.middle.map(f64::to_bits));
                words.push(zone.reach.to_bits());
            }
        }
        let fallback;
        let floor = match ground {
            Some(ground) if limits.habitat.is_some() => {
                let look = match world.get::<TerrainLook>(ground.entity) {
                    Some(look) => look,
                    None => {
                        fallback = TerrainLook::default();
                        &fallback
                    }
                };
                // The bank lives in the world. A change to a picture or a colour never replants it.
                let mut hash = StateHash::new();
                place.hash_state(&mut hash);
                look.bank.hash_state(&mut hash);
                look.steep.hash_state(&mut hash);
                look.peaks_from.hash_state(&mut hash);
                look.shore_to.hash_state(&mut hash);
                words.push(hash.finish());
                Floor::Terrain { ground, look }
            }
            Some(ground) => Floor::Land(&ground.field),
            None => Floor::Level(size),
        };
        let hash = part_of(item, &words);
        let what = make(&Rules { floor, limits, seed, zone, clearings: &clearings }, hash);
        let terrain = ground.map(|g| g.entity);
        let ground = ground.map(|g| g.field.clone());
        Some(Grown { place, terrain, ground, size, hash, what })
    }

    /// The things of a scatter. `None` if there is no ground for it.
    pub fn things(
        &mut self,
        world: &World,
        entity: Entity,
        grounds: &Grounds,
        around: &dyn Around,
    ) -> Option<Grown<Vec<Thing>>> {
        let scatter = world.get::<Scatter>(entity)?;
        let own = (scatter.radius, scatter.area, &scatter.limits, scatter.seed);
        // A change of appearance must not replace colliders or bring back removed prefabs.
        let placement;
        let key = if scatter.blend.is_some() || scatter.natural.is_some() {
            placement = Scatter { blend: None, natural: None, ..scatter.clone() };
            &placement
        } else {
            scatter
        };
        self.grow(world, entity, grounds, around, key, own, |rules, hash| {
            self.things.get(hash, || Arc::new(places(scatter, rules)))
        })
    }
    /// Where the grass of a meadow is thick.
    pub fn cover(
        &mut self,
        world: &World,
        entity: Entity,
        grounds: &Grounds,
        around: &dyn Around,
    ) -> Option<Grown<Cover>> {
        let grass = world.get::<Grass>(entity)?;
        let own = (grass.radius, grass.area, &grass.limits, grass.seed);
        // Its colors do not move it.
        let part = Where { limits: grass.limits.clone(), seed: grass.seed };
        self.grow(world, entity, grounds, around, &part, own, |rules, hash| {
            self.covers.get(hash, || Arc::new(cover(rules)))
        })
    }

    /// What is wrong with the land as it is written.
    pub fn problems(&mut self, world: &World, around: &dyn Around) -> Vec<Fault> {
        let mut faults = Vec::new();
        let grounds = self.gather(world, around, &|_| true, Some(&mut faults));
        if world.first::<Scatter>().is_none() && world.first::<Grass>().is_none() {
            return faults;
        }
        let bare = |label: &str, what: &str| {
            Fault::new(format!("`{label}` has {what} but no ground: no terrain, plane or box is at or below it"))
                .fix("put it on the entity of a terrain, attach it to one, or give it a `radius`")
        };
        for (entity, scatter) in world.all::<Scatter>() {
            let label = world.label(entity);
            let Some(grown) = self.things(world, entity, &grounds, around) else {
                faults.push(bare(&label, "a scatter"));
                continue;
            };
            if let Some(fault) = endless(&label, "scatter", scatter.area, &grown) {
                faults.push(fault);
                continue;
            }
            let own = (scatter.radius, scatter.area, &scatter.limits, scatter.seed);
            let looked = self.grow(world, entity, &grounds, around, scatter, own, |rules, _| {
                // Only their number.
                Arc::new(squares(scatter, rules))
            });
            let looked = looked.map_or(0, |grown| *grown.what);
            if looked > MOST_SQUARES {
                let fault = Fault::new(format!(
                    "`{label}` looks at {looked} places for its things, and {MOST_SQUARES} is the most, so they stand \
                     further apart"
                ));
                faults.push(
                    fault.fix("give a smaller `density`, or a `radius` or `area` that is not so long and narrow"),
                );
            }
            let wanted = expected(scatter, grown.size);
            if wanted > MOST_THINGS as f64 * 0.9 {
                let fault = Fault::new(format!("`{label}` asks for {wanted:.0} things, and {MOST_THINGS} is the most"));
                faults.push(fault.fix("give a smaller `density` or `radius`; for a meadow take `grass`"));
            }
            if !scatter.prefabs.is_empty() && grown.what.len() > MOST_PREFABS {
                let cause =
                    format!("`{label}` has room for {} prefabs, and {MOST_PREFABS} is the most", grown.what.len());
                faults
                    .push(Fault::new(cause).fix("give a smaller `density`, or take `models` if they only stand there"));
            }
            if grown.what.is_empty() && wanted > 20. {
                let fault = Fault::new(format!("`{label}` finds no place for anything"));
                faults
                    .push(fault.fix("look at its `limits`: `slope`, `height`, `paths` and `clumps`, and at clearings"));
            }
        }
        for (entity, grass) in world.all::<Grass>() {
            let label = world.label(entity);
            faults.extend(match self.cover(world, entity, &grounds, around) {
                Some(grown) => endless(&label, "grass", grass.area, &grown),
                None => Some(bare(&label, "grass")),
            });
        }
        for (entity, clearing) in world.all::<Clearing>() {
            for name in &clearing.of {
                if world.find(name).is_none() {
                    let names: Vec<&str> = (world.all::<Scatter>().map(|(entity, _)| entity))
                        .chain(world.all::<Grass>().map(|(entity, _)| entity))
                        .filter_map(|entity| world.name(entity))
                        .collect();
                    let fault = Fault::new(format!(
                        "the clearing `{}` is for `{name}`, which is not there",
                        world.label(entity)
                    ));
                    faults.push(fault.fix(closest(name, names.into_iter())));
                }
            }
        }
        faults
    }
}

/// What is wrong with an `area` that cannot be filled. On a terrain a very large one is all of it.
fn endless<T>(label: &str, what: &str, area: Option<Vec2>, grown: &Grown<T>) -> Option<Fault> {
    let sides = area.map_or([0.; 2], |area| area.to_array());
    if sides.iter().any(|side| side.is_nan() || *side < 0.) {
        let near = sides.map(|side| if side.is_finite() { side.abs() } else { 0. });
        let cause = format!("`{label}` has a {what} with an area of {} x {} metres", sides[0], sides[1]);
        let fix = format!("give two lengths that are not below 0, such as `area = [{}, {}]`", near[0], near[1]);
        return Some(Fault::new(cause).fix(fix));
    }
    (grown.ground.is_none() && !grown.size.is_finite()).then(|| {
        Fault::new(format!("`{label}` has a {what} without an end and no ground below it, so nothing grows"))
            .fix("give a finite `radius` or `area`, or put it on a terrain, where a very large one is all of it")
    })
}

/// What decides where grass grows.
#[derive(Clone, Debug, PartialEq, Reflect)]
struct Where {
    limits: Limits,
    seed: u32,
}

/// The entity stands on the terrain below it, whatever height is written, so that nobody has to know the heights. The
/// lowest point of its `mesh` or collider comes there, so add no half of its height. A model stands on its own zero. What
/// moves by itself, with a `body` or a `character`, is only put there once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct OnGround {
    /// How high the lowest point is above the ground, in metres. Below 0 it is sunk in.
    pub offset: f32,
    /// 0 stands upright, 1 lies along the slope.
    #[reflect(min = 0, max = 1)]
    pub lean: f32,
    /// Whether something that moves by itself was put there.
    #[reflect(memory)]
    pub done: bool,
}

/// On a scatter with `prefabs`: what has grown its entities. And on each of them, so that they are found again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
pub struct Planted {
    #[reflect(memory)]
    pub hash: u64,
}

/// The most entities that one scatter makes of `prefabs`.
pub const MOST_PREFABS: usize = 1000;

/// Give each scatter with `prefabs` its entities, as parts of it. They only come again when the land or the scatter
/// has changed, so what a game has removed stays away. `make` spawns a prefab by its name.
pub fn plant(
    world: &mut World,
    store: &mut Store,
    around: &dyn Around,
    mut make: impl FnMut(&mut World, &str, Transform) -> Option<Entity>,
) {
    let all: Vec<Entity> = world.all::<Scatter>().filter(|(_, one)| !one.prefabs.is_empty()).map(|(e, _)| e).collect();
    let bare: Vec<Entity> = (world.all::<Planted>().map(|(entity, _)| entity))
        .filter(|entity| world.has::<Scatter>(*entity) && !all.contains(entity))
        .collect();
    if all.is_empty() && bare.is_empty() {
        return;
    }
    let grounds = store.grounds(world, around);
    for entity in all.into_iter().chain(bare) {
        let grown = store.things(world, entity, &grounds, around);
        let Some(scatter) = world.get::<Scatter>(entity).cloned() else { continue };
        let grown = grown.filter(|_| !scatter.prefabs.is_empty());
        let hash = grown.as_ref().map_or(0, |grown| grown.hash);
        if world.get::<Planted>(entity).map_or(0, |known| known.hash) == hash {
            continue;
        }
        let old = world.children(entity).iter().copied().filter(|child| world.has::<Planted>(*child));
        for child in old.collect::<Vec<_>>() {
            world.despawn(child);
        }
        world.insert(entity, Planted { hash });
        let Some(grown) = grown else { continue };
        let to = world.global(entity).affine_inverse() * grown.place;
        for thing in grown.what.iter().take(MOST_PREFABS) {
            let place = to * thing.place();
            let place = Transform {
                position: place.origin,
                rotation: place.basis.get_rotation_quaternion(),
                scale: place.basis.get_scale(),
            };
            if let Some(made) = make(world, &scatter.prefabs[thing.kind as usize], place)
                && world.attach(made, Some(entity)).is_ok()
            {
                world.insert(made, Planted { hash });
            }
        }
    }
}

/// Put everything with [`OnGround`] where the ground is. `low` tells how far the lowest point of an entity is below its
/// position, and `moves` whether it moves by itself.
pub fn stand(
    world: &mut World,
    grounds: &Grounds,
    low: impl Fn(&World, Entity) -> f32,
    moves: impl Fn(&World, Entity) -> bool,
) {
    let mut news = Vec::new();
    for (entity, own) in world.all::<OnGround>() {
        let once = moves(world, entity);
        let Some(place) = world.get::<Transform>(entity).filter(|_| !(once && own.done)) else { continue };
        let above = world.parent(entity).map(|parent| world.global(parent));
        let there = above.map_or(place.position, |above| above * place.position);
        let Some(ground) = grounds.at(there) else { continue };
        let up = Vec3::UP * (1. - f64::from(own.lean)) + ground.normal * f64::from(own.lean);
        let target = ground.at + up.normalized() * f64::from(low(world, entity) + own.offset);
        // Only up and down. A leaning thing would else creep along the slope.
        let target = Vec3::new(
            there.x,
            if own.lean > 0. { target.y } else { ground.at.y + low(world, entity) + own.offset },
            there.z,
        );
        let mut new = *place;
        new.position = above.map_or(target, |above| above.affine_inverse() * target);
        if own.lean > 0. {
            let turned = above.map_or(place.rotation, |above| above.basis.get_rotation_quaternion() * place.rotation);
            let own_up = turned * Vec3::UP;
            let level = agentengine_core::Quat::from_vectors(own_up, up.normalized()) * turned;
            let local = above.map_or(level, |above| above.basis.get_rotation_quaternion().inverse() * level);
            if local.angle_to(place.rotation) > 1e-4 {
                new.rotation = local.normalized();
            }
        }
        if (new.position - place.position).length() < 1e-5 {
            new.position = place.position;
        }
        if new != *place || once {
            news.push((entity, new, once));
        }
    }
    for (entity, new, once) in news {
        if let Some(place) = world.get_mut::<Transform>(entity).filter(|place| **place != new) {
            *place = new;
        }
        if once && let Some(own) = world.get_mut::<OnGround>(entity) {
            own.done = true;
        }
    }
}

/// All solid things of a scatter as one shape for the physics, seen from the entity of the scatter. `forms` has one
/// block for each kind.
pub fn blocks(grown: &Grown<Vec<Thing>>, forms: &[Block], seen_from: Transform3D) -> Block {
    let to = seen_from.affine_inverse() * grown.place;
    let mut all = Block::default();
    for thing in grown.what.iter() {
        let place = to * thing.place();
        let Some(form) = forms.get(thing.kind as usize) else { continue };
        let first = all.points.len() as u32;
        all.points.extend(form.points.iter().map(|point| place * *point));
        all.triangles.extend(form.triangles.iter().map(|corners| corners.map(|corner| corner + first)));
    }
    all
}
