//! Over how much ground the bodies of mods lie. A body on a field of heights, on triangles or on tiles is compared in each
//! tick with all of them within the upright box around it. One of 200 m does as much work there as many thousand small ones,
//! and counts as one body.
//!
//! The box depends on how the body is turned, and the physics turns it. So the box is taken that it can have at most.
//!
//! What grows on the ground is counted here too, by the squares in which the engine looks for a place. A long and narrow
//! area has few plants in very many of them.
#[cfg(feature = "physics")]
use super::inside::{Blocks, Hollow};
use super::shapes::{Field, Loose, Place, all, movers, places};
use crate::base::Base;
use agentengine_core::Vec2;
use agentengine_land::{Floor, Grass, Rules, Scatter, Terrain, Zone, squares};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::take;

/// So many cells all mods together may lie over.
pub(super) const CELLS: usize = 4096;
/// So many of them are free for each body: an ordinary one costs no more than its place among the bodies.
pub(super) const FREE: usize = 16;
/// A box of 2 m fits in one of so many metres, however it turns. On triangles of a level a body only counts for what it
/// touches beyond that: how fine a level is for ordinary bodies is the choice of the game.
pub(super) const ORDINARY: f64 = 3.5;
/// For a larger one no more than this is free. A level that is scaled flat looks as if all of it lay in one place.
const FINEST: f64 = 1024.;
/// Triangles that a mod brings can all lie in one place, below all bodies. So a body fewer for each so many pairs of them.
pub(super) const LOOSE: usize = 32;
/// In so many squares the engine may look for a place for all that grows because of mods. That takes a few milliseconds,
/// and again whenever something there changes.
pub(super) const SQUARES: usize = 1 << 20;
/// A meadow has at most so many along each side, whatever its size. All of them count as one of this many.
const MEADOW: f64 = 1024.;
const FINE: f64 = 16.;

/// All that is fine ground in a world. It is renewed after each act that can change them, so whoever computes a tick again
/// counts the same.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ground {
    parts: BTreeMap<Entity, Part>,
    /// Those of them that count together.
    loose: Loose,
    /// Those of a prefab that is not in this world yet.
    more: Vec<Part>,
    /// How it was before the last act.
    before: Vec<(Entity, Option<Part>)>,
    /// No terrain is longer than this along x and z. It only grows during a tick, so an act that was undone can have left
    /// more than there is.
    longest: [f64; 2],
    /// All that moves, as soon as somebody asks for it.
    #[cfg(feature = "physics")]
    bodies: Option<Vec<(Entity, Blocks)>>,
}

/// One of them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    /// In space and in the plane.
    places: [Place; 2],
    #[cfg(feature = "physics")]
    hollows: Vec<Hollow>,
}

impl Ground {
    pub fn of(world: &World, base: &Base) -> Self {
        #[cfg(feature = "physics")]
        base.library.turn_meshes();
        let parts: BTreeMap<_, _> =
            all(world).into_iter().filter_map(|one| Some((one, part(world, one, base)?))).collect();
        let mut loose = Loose::default();
        parts.values().for_each(|part| loose.add(&part.places));
        Self { parts, loose, longest: longest(world), ..Self::default() }
    }
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty() && self.longest == [0.; 2]
    }
    /// This and that of another world.
    pub fn with(&self, other: &Self) -> Self {
        let more: Vec<_> = other.parts.values().cloned().collect();
        let mut loose = self.loose.clone();
        more.iter().for_each(|part| loose.add(&part.places));
        let longest = larger(self.longest, other.longest);
        Self { loose, more, before: Vec::new(), longest, ..self.clone() }
    }

    /// After an act that has made, moved or changed these. Whether it is another ground now.
    pub fn renew(&mut self, world: &World, all: &BTreeSet<Entity>, base: &Base) -> bool {
        self.before.clear();
        for one in all {
            let now = part(world, *one, base);
            if self.parts.get(one) != now.as_ref() {
                let old = self.put(*one, now);
                self.before.push((*one, old));
            }
        }
        let old = self.longest;
        if all.iter().any(|one| world.has::<Terrain>(*one)) {
            self.longest = larger(old, longest(world));
        }
        !self.before.is_empty() || self.longest != old
    }
    /// The last act was undone.
    pub fn undo(&mut self) {
        for (one, old) in take(&mut self.before) {
            self.put(one, old);
        }
    }
    fn put(&mut self, one: Entity, now: Option<Part>) -> Option<Part> {
        now.iter().for_each(|now| self.loose.add(&now.places));
        let old = match now {
            Some(now) => self.parts.insert(one, now),
            None => self.parts.remove(&one),
        };
        old.iter().for_each(|old| self.loose.take(&old.places));
        old
    }
    /// After somebody has removed something.
    pub fn sweep(&mut self, world: &World) {
        self.before.clear();
        let gone: Vec<_> = self.parts.keys().copied().filter(|one| !world.contains(*one)).collect();
        for one in gone {
            self.put(one, None);
        }
    }

    /// Over how many cells, pairs of triangles or tiles this entity can lie, without those that are free. One that stays
    /// where it is costs nothing.
    pub fn under(&self, world: &World, one: Entity, base: &Base) -> usize {
        if self.parts.is_empty() && self.more.is_empty() {
            return 0;
        }
        let over = |dimension: usize, side: f64| {
            let below = |side: f64, [cell, count]: Field| {
                let cells = side / cell + 1.;
                // These are all if somebody has made a number too large for it.
                if cells.is_finite() { (cells * cells).min(count) } else { count }
            };
            let fields = self.parts.values().chain(&self.more).filter_map(|part| part.places[dimension].field);
            let even = (fields.map(|field| below(side, field)).sum::<f64>() as usize).saturating_sub(FREE);
            if side <= ORDINARY {
                return even;
            }
            let loose = |side| self.loose.below(dimension, side);
            even.saturating_add((loose(side) - loose(ORDINARY).min(FINEST)) as usize)
        };
        let all = movers(world, one, base).into_iter();
        all.fold(0, |sum, own| sum.saturating_add(over(own.dimension, own.side).saturating_mul(own.count)))
    }
}

fn part(world: &World, one: Entity, base: &Base) -> Option<Part> {
    let part = Part {
        places: places(world, one, base),
        #[cfg(feature = "physics")]
        hollows: super::shapes::hollows(world, one, base),
    };
    Some(part).filter(|part| *part != Part::default())
}

#[cfg(feature = "physics")]
impl Ground {
    /// Before somebody asks for what lies in a mesh.
    pub fn look(&mut self, world: &World, base: &Base) {
        self.bodies.get_or_insert_with(|| {
            let all = super::shapes::moving(world).into_iter();
            let all = all.map(|one| (one, super::shapes::blocks(world, one, base)));
            all.filter(|(_, blocks)| !blocks.all.is_empty()).collect()
        });
    }
    pub fn is_hollow(&self, one: Entity) -> bool {
        self.parts.get(&one).is_some_and(|part| !part.hollows.is_empty())
    }
    /// In how many steps the physics compares these boxes with all meshes, and no more than `most`.
    pub(super) fn inside(&self, blocks: &Blocks, most: usize) -> usize {
        blocks.steps(self.parts.values().chain(&self.more).flat_map(|part| &part.hollows), most)
    }
    /// The same for the meshes that are not there yet.
    pub(super) fn inside_more(&self, blocks: &Blocks, most: usize) -> usize {
        blocks.steps(self.more.iter().flat_map(|part| &part.hollows), most)
    }
    pub fn has_more(&self) -> bool {
        self.more.iter().any(|part| !part.hollows.is_empty())
    }
    /// The same for the meshes of one entity and all that moves, but for those that are counted themselves.
    pub fn holds(&self, one: Entity, is_counted: &dyn Fn(Entity) -> bool, most: usize) -> usize {
        self.parts.get(&one).map_or(0, |part| self.around(&part.hollows, is_counted, most))
    }
    /// The same for the meshes that are not there yet.
    pub fn takes(&self, is_counted: &dyn Fn(Entity) -> bool, most: usize) -> usize {
        self.more.iter().fold(0, |sum, part| sum + self.around(&part.hollows, is_counted, most - sum))
    }
    fn around(&self, hollows: &[Hollow], is_counted: &dyn Fn(Entity) -> bool, most: usize) -> usize {
        let others = self.bodies.iter().flatten().filter(|(one, _)| !hollows.is_empty() && !is_counted(*one));
        others.fold(0, |sum, (_, blocks)| sum + blocks.steps(hollows.iter(), most - sum))
    }
}

fn longest(world: &World) -> [f64; 2] {
    let sizes = world.all::<Terrain>().map(|(_, land)| land.size.to_array().map(f64::from));
    sizes.fold([0.; 2], larger)
}
fn larger(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0].max(b[0]), a[1].max(b[1])]
}

impl Ground {
    /// In how many squares at most the engine looks for a place for what grows because of this entity. It lays a grid over
    /// all of the ground, with one thing in each square, and looks at those that the `radius` or `area` can reach. On what
    /// ground it grows is not asked: the largest that there is counts.
    pub fn squares(&self, world: &World, one: Entity) -> usize {
        let (wood, meadow) = (world.get::<Scatter>(one), world.get::<Grass>(one));
        if wood.is_none() && meadow.is_none() {
            return 0;
        }
        let above = std::iter::successors(Some(one), |one| world.parent(*one));
        let tops =
            above.filter_map(|one| crate::ground::top(world, one)).map(|(size, _)| size.to_array().map(f64::from));
        let ground = tops.fold(self.longest, larger);
        let scale = world.global(one).basis.get_scale().abs();
        let scale = f64::from(scale.x.max(scale.z));
        let wood = wood.map_or(0, |wood| {
            let on = |size: [f64; 2], zone: Option<Zone>| {
                let floor = Floor::Level(Vec2::new(size[0] as f32, size[1] as f32));
                squares(wood, &Rules { floor, limits: &wood.limits, seed: 0, zone, clearings: &[] })
            };
            let own = wood.area.or(wood.radius.map(|radius| Vec2::splat(radius * 2.)));
            let Some(own) = own.map(|own| own.to_array().map(f64::from)) else { return on(ground, None) };
            // Somewhere on that ground, and turned as it can be. The edge is ragged by up to 1.5 m.
            let reach = wood.area.map_or(own[0], |_| own[0].hypot(own[1])) / 2. * scale;
            let to = [[1., 0.], [0., 1.], [0., 0.]];
            let zone = Zone { to, middle: [0.; 2], reach, radius: reach, half: None, soft: 1.5 };
            on(ground, Some(zone)).max(on(own, None))
        });
        let meadow = meadow.map_or(0., |meadow| {
            // With a habitat it looks at each quarter of a metre.
            let rate = if meadow.limits.habitat.is_some() { 4. } else { 1. };
            let own = meadow.area.or(meadow.radius.map(|radius| Vec2::splat(radius * 2.)));
            let own = own.map_or([0.; 2], |own| own.to_array().map(f64::from));
            let [x, z] = larger(ground, own).map(|long| (long * rate).ceil().clamp(1., MEADOW));
            x * z / FINE
        });
        usize::try_from(wood).unwrap_or(usize::MAX).saturating_add(meadow.ceil() as usize)
    }
}
