//! How much of the ground a body can touch at once. The physics compares it in each tick with every cell, triangle or tile
//! within the upright box around it, so what is here says how fine a ground is and how large a body.
use crate::base::Base;
#[cfg(feature = "physics")]
use crate::physics::{Body, BodyKind, Character, Collider, Shape};
#[cfg(feature = "physics-flat")]
use crate::physics::{Body2, Character2, Collider2, Shape2};
#[cfg(feature = "physics-flat")]
use agentengine_core::Vec2;
#[cfg(feature = "physics")]
use agentengine_core::Vec3;
use agentengine_world::{Entity, World};

/// The smallest side of a cell in metres, and how many there are.
pub(super) type Field = [f64; 2];

/// What one entity is of the ground, in space or in the plane.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Place {
    /// Even ground: heights, tiles, and trunks that stand as close as the scatter says. There are few of these.
    pub field: Option<Field>,
    /// Any other shape of many parts. In each thousand of a level nobody can touch all, so all of the world count together.
    pub loose: Sizes,
}

/// How many parts there are of each size, in half squares: a triangle is one, and all others are two. The sizes are steps
/// of a quarter of a power of two, from 1 square centimetre up, and each stands for its smallest one. With a mean in their
/// place one very large part would make all the others look large too.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sizes(Vec<(u8, u64)>);
const SIZES: usize = 128;
impl Sizes {
    /// So many halves of squares with this area.
    fn add(&mut self, area: f64, halves: u64) {
        let squared = (area * 1e4) * (area * 1e4);
        self.put(step(0, squared * squared), halves);
    }
    fn put(&mut self, size: u8, halves: u64) {
        match self.0.binary_search_by_key(&size, |one| one.0) {
            Ok(at) => self.0[at].1 = self.0[at].1.saturating_add(halves),
            Err(at) => self.0.insert(at, (size, halves)),
        }
    }
    /// As squares.
    pub fn count(&self) -> usize {
        self.0.iter().map(|one| one.1).fold(0, u64::saturating_add).div_ceil(2) as usize
    }
}
/// The size that is so many times this one, given as the fourth power of the area. It is rounded down, by the exponent of the
/// number alone, so each computer finds the same.
fn step(size: u8, times: f64) -> u8 {
    if times.is_nan() {
        return 0;
    }
    let exponent = (times.to_bits() >> 52 & 0x7ff) as i32 - 1023;
    (i32::from(size) + exponent).clamp(0, SIZES as i32 - 1) as u8
}
/// The side in metres of a square with this size.
fn side(size: usize) -> f64 {
    ((1_u128 << size) as f64).sqrt().sqrt().sqrt() / 100.
}

/// All of a world, in space and in the plane.
#[derive(Clone, Debug)]
pub(super) struct Loose([[u64; SIZES]; 2]);
impl Default for Loose {
    fn default() -> Self {
        Self([[0; SIZES]; 2])
    }
}
impl Loose {
    pub fn add(&mut self, places: &[Place; 2]) {
        self.change(places, u64::wrapping_add);
    }
    pub fn take(&mut self, places: &[Place; 2]) {
        self.change(places, u64::wrapping_sub);
    }
    fn change(&mut self, places: &[Place; 2], by: fn(u64, u64) -> u64) {
        for (all, place) in self.0.iter_mut().zip(places) {
            place
                .loose
                .0
                .iter()
                .for_each(|&(size, halves)| all[usize::from(size)] = by(all[usize::from(size)], halves));
        }
    }
    /// How many squares can lie side by side below a box with this side, the smallest first. Those at its edge count too.
    pub fn below(&self, dimension: usize, box_side: f64) -> f64 {
        let (mut sum, mut room) = (0., 1.);
        for (size, halves) in self.0[dimension].iter().enumerate().filter(|(_, halves)| **halves > 0) {
            let count = *halves as f64 / 2.;
            let along = box_side / side(size) + 1.;
            let share = count / (along * along);
            if share >= room {
                return sum + room * along * along;
            }
            (sum, room) = (sum + count, room - share);
        }
        sum
    }
}

/// Somebody who can touch the ground: how wide the box is that holds it however it turns, with its way in one tick, and how
/// often it looks.
#[derive(Clone, Copy, Debug)]
pub(super) struct Mover {
    pub dimension: usize,
    pub side: f64,
    pub count: usize,
}

#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn even(field: Field) -> Place {
    Place { field: Some(field), ..Place::default() }
}
/// Squares with these areas.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn squares(areas: impl Iterator<Item = f64>) -> Place {
    let mut own = Place::default();
    areas.for_each(|area| own.loose.add(area, 2));
    own
}
/// Triangles with these areas. Each is half of a square.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn halves(areas: impl Iterator<Item = f64>) -> Place {
    let mut own = Place::default();
    areas.for_each(|area| own.loose.add(area * 2., 1));
    own
}
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn both(mut a: Place, b: Place) -> Place {
    a.field = match (a.field, b.field) {
        (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1] + b[1]]),
        (a, b) => a.or(b),
    };
    b.loose.0.into_iter().for_each(|(size, halves)| a.loose.put(size, halves));
    a
}
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn scaled(place: Place, by: f64) -> Place {
    let field = place.field.map(|[cell, count]| [cell * by, count]);
    let mut loose = Sizes::default();
    let squared = by * by;
    let times = squared * squared * (squared * squared);
    place.loose.0.into_iter().for_each(|(size, halves)| loose.put(step(size, times), halves));
    Place { field, loose }
}

/// For how many bodies a hull with so many corners counts: as often as they can be halved, and above 32 of them twice as
/// often.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn halved(corners: usize) -> usize {
    let times = (corners.max(2) - 1).ilog2() as usize + 1;
    times + times.saturating_sub(5)
}
/// How many different places there are among these.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
pub(super) fn distinct<const N: usize>(points: impl ExactSizeIterator<Item = [f32; N]>) -> usize {
    // The same place twice is rare in a long list, and to look for it takes long.
    if points.len() > 1024 {
        return points.len();
    }
    // 0 and -0 are one place.
    let mut all: Vec<_> = points.map(|point| point.map(|x| (x + 0.).to_bits())).collect();
    all.sort_unstable();
    all.dedup();
    all.len()
}

/// For how many bodies this counts that a mod has made or moved, because all others can lie on it.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn price(place: &Place) -> usize {
    let count = place.field.map_or(0., |[_, count]| count);
    let field = if count.is_finite() { (count as usize).div_ceil(super::cells::FREE) } else { 1 };
    field.max(place.loose.count().div_ceil(super::cells::LOOSE)).max(1)
}

/// What this entity is of the ground.
pub(super) fn places(world: &World, one: Entity, base: &Base) -> [Place; 2] {
    _ = (world, one, base);
    [
        #[cfg(feature = "physics")]
        space::place(world, one, base),
        #[cfg(not(feature = "physics"))]
        Place::default(),
        #[cfg(feature = "physics-flat")]
        plane::place(world, one),
        #[cfg(not(feature = "physics-flat"))]
        Place::default(),
    ]
}

/// All that can be ground.
pub(super) fn all(world: &World) -> Vec<Entity> {
    let mut found = Vec::new();
    found.extend(world.all::<agentengine_land::Terrain>().map(|(one, _)| one));
    found.extend(world.all::<agentengine_land::Scatter>().map(|(one, _)| one));
    found.extend(world.all::<agentengine_sprite::Tilemap>().map(|(one, _)| one));
    #[cfg(any(feature = "physics", feature = "physics-flat"))]
    found.extend(world.all::<crate::Solid>().map(|(one, _)| one));
    #[cfg(feature = "physics")]
    found.extend(world.all::<Collider>().filter(|(_, own)| space::is_fine(&own.shape)).map(|(one, _)| one));
    #[cfg(feature = "physics-flat")]
    found.extend(world.all::<Collider2>().filter(|(_, own)| plane::is_fine(&own.shape)).map(|(one, _)| one));
    found.sort_unstable();
    found.dedup();
    found
}

/// All that this entity moves. One that stays where it is touches nothing.
pub(super) fn movers(world: &World, one: Entity, base: &Base) -> Vec<Mover> {
    let mut all = Vec::new();
    #[cfg(feature = "physics")]
    space::movers(world, one, base, &mut all);
    #[cfg(feature = "physics-flat")]
    plane::movers(world, one, &mut all);
    _ = (world, one, base);
    all
}

#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn above<B: agentengine_reflect::Component>(world: &World, one: Entity) -> Option<&B> {
    std::iter::successors(Some(one), |one| world.parent(*one)).find_map(|one| world.get::<B>(one))
}

#[cfg(feature = "physics-flat")]
pub(super) use plane::{field as field2, hull as hull2, is_hollow as is_hollow2, tiles};
#[cfg(feature = "physics")]
pub(super) use space::{blocks, drawn, field, hollows, is_hollow, moving, triangles};

#[cfg(feature = "physics")]
mod space {
    use super::super::inside::{Block, Blocks, Hollow, placed};
    use super::*;
    use agentengine_core::Transform3D;
    use agentengine_land::{FORMS, Plant, Scatter, Terrain, block};
    use std::collections::BTreeSet;
    use std::sync::OnceLock;

    /// Of triangles that no file has.
    const UNKNOWN: Field = [0.5, f64::INFINITY];

    pub fn is_fine(shape: &Shape) -> bool {
        match shape {
            Shape::Heights { .. } | Shape::Mesh { .. } | Shape::Model { hull: false, .. } => true,
            Shape::Compound { parts } => parts.len() > 1 || parts.iter().any(|part| is_fine(&part.shape)),
            _ => false,
        }
    }

    pub fn place(world: &World, one: Entity, base: &Base) -> Place {
        let land = world.get::<Terrain>(one).filter(|land| land.solid).map(|land| {
            let sides = land.size.to_array();
            let counts = sides.map(|side| f64::from(agentengine_land::cells(side, land.cell)));
            [(f64::from(sides[0]) / counts[0]).min(f64::from(sides[1]) / counts[1]), counts[0] * counts[1]]
        });
        let wood = world.get::<Scatter>(one).filter(|wood| wood.is_solid()).map(trunks);
        let grown = [land, wood].into_iter().flatten().map(even);
        let grown = grown.fold(Place::default(), both);
        let own = match (drawn(world, one, false), world.get::<Collider>(one)) {
            (Some(shape), _) => fine(&shape, base),
            (None, Some(own)) if grown == Place::default() || !is_given(&own.shape) => fine(&own.shape, base),
            _ => Place::default(),
        };
        let scale = world.global(one).basis.get_scale().abs();
        scaled(both(grown, own), f64::from(scale.x.min(scale.y).min(scale.z)))
    }
    /// At the end of the tick the engine gives something solid the shape of what is drawn.
    pub fn drawn(world: &World, one: Entity, moves: bool) -> Option<Shape> {
        let mesh = world.get::<crate::Mesh>(one).filter(|_| world.has::<crate::Solid>(one));
        mesh.map(|mesh| crate::bodies::shape_of(mesh, moves))
    }
    fn is_given(shape: &Shape) -> bool {
        matches!(shape, Shape::Model { name, .. } if crate::ground::is_land(name))
    }

    /// One thing stands in each square.
    fn trunks(wood: &Scatter) -> Field {
        static ROCK: OnceLock<usize> = OnceLock::new();
        let count = |plant| (0..FORMS).map(|nth| block(plant, nth).triangles.len()).max().unwrap_or(0);
        let triangles = match wood.plant {
            // Around each model goes a hull with eight sides.
            _ if !wood.models.is_empty() => 22,
            Plant::Rock => *ROCK.get_or_init(|| count(Plant::Rock)),
            plant => count(plant),
        };
        let each = triangles as f64 / 2.;
        let density = f64::from(wood.density) / 100. * each;
        let own = wood.area.map(|area| f64::from(area.x) * f64::from(area.y));
        let own = own.or_else(|| wood.radius.map(|radius| 4. * f64::from(radius) * f64::from(radius)));
        let most = agentengine_land::MOST_THINGS as f64 * each;
        [1. / density.sqrt(), own.map_or(most, |own| (own.abs() * density).min(most))]
    }

    fn fine(shape: &Shape, base: &Base) -> Place {
        match shape {
            Shape::Heights { size, columns, heights } => {
                let rows = heights.len() / (*columns).max(1) as usize;
                let counts = [f64::from(*columns), rows as f64].map(|count| (count - 1.).max(1.));
                let cell = (f64::from(size.x).abs() / counts[0]).min(f64::from(size.y).abs() / counts[1]);
                even([cell, counts[0] * counts[1]])
            }
            Shape::Mesh { points, triangles } => base.library.mesh(points, triangles).place.clone().unwrap_or_default(),
            Shape::Model { name, hull: false } => {
                base.library.solid(name).place.clone().unwrap_or_else(|| even(UNKNOWN))
            }
            Shape::Compound { parts } => {
                let each = |shape: &Shape| if is_fine(shape) { fine(shape, base) } else { sides(around(shape, base)) };
                parts.iter().map(|part| each(&part.shape)).fold(Place::default(), both)
            }
            _ => Place::default(),
        }
    }
    /// A part that goes so far from its middle.
    fn sides(reach: f64) -> Place {
        squares([2. * reach * reach].into_iter())
    }

    /// Of a shape made of triangles.
    pub fn triangles(points: &[Vec3], triangles: &[[u32; 3]]) -> Place {
        let point = |at: u32| points.get(at as usize).copied().unwrap_or_default();
        let area = |[a, b, c]: &[u32; 3]| {
            let (a, b, c) = (point(*a), point(*b), point(*c));
            f64::from((b - a).cross(c - a).length() as f32) / 2.
        };
        halves(triangles.iter().map(area))
    }

    pub fn movers(world: &World, one: Entity, base: &Base, all: &mut Vec<Mover>) {
        let body = above::<Body>(world, one);
        let walks = world.has::<Character>(one);
        let (limbs, limb) = limbs(world, one, base);
        if !walks && limbs == 0 && body.is_none_or(|body| body.kind == BodyKind::Fixed) {
            return;
        }
        let scale = world.global(one).basis.get_scale().abs();
        let scale = f64::from(scale.x.max(scale.y).max(scale.z));
        // What is fast is also looked for on its way.
        let way = body.map_or(0., |body| f64::from(body.velocity.length() as f32)) / 60.;
        let side = |reach: f64| 2. * reach * scale + way;
        // Whoever walks looks around with many rays.
        let count = if walks { super::super::bodies::WALKS } else { 1 };
        all.push(Mover { dimension: 0, side: side(reach(world, one, base)), count });
        all.push(Mover { dimension: 0, side: side(limb), count: limbs });
    }

    /// For how many bodies ground counts that a mod has made or moved. Those of the game can lie on it.
    pub fn field(shape: &Shape, base: &Base) -> usize {
        // A copy of the ground that the engine has made for somebody else.
        if is_given(shape) {
            return 1 << 20;
        }
        // Of two hulls each corner of the one is looked for in the other.
        let corners = match shape {
            Shape::Hull { points } => distinct(points.iter().map(|point| point.to_array())),
            Shape::Model { name, hull: true } => base.library.solid(name).corners,
            shape => return price(&fine(shape, base)),
        };
        halved(corners)
    }

    /// All meshes of this entity, at their places in the world.
    pub fn hollows(world: &World, one: Entity, base: &Base) -> Vec<Hollow> {
        let mut all = Vec::new();
        let at = world.global(one);
        match (drawn(world, one, false), world.get::<Collider>(one)) {
            (Some(shape), _) => meshes(&shape, at, base, &mut all),
            (None, Some(own)) if is_fine(&own.shape) => {
                meshes(&own.shape, placed(&at, own.offset, own.rotation), base, &mut all);
            }
            _ => {}
        }
        all
    }
    fn meshes(shape: &Shape, at: Transform3D, base: &Base, all: &mut Vec<Hollow>) {
        let solid = match shape {
            Shape::Compound { parts } => {
                return parts
                    .iter()
                    .for_each(|part| meshes(&part.shape, placed(&at, part.offset, part.rotation), base, all));
            }
            Shape::Mesh { points, triangles } => base.library.mesh(points, triangles),
            // Of ground from heights the cells count.
            Shape::Model { name, hull: false } if !crate::ground::is_land(name) => base.library.solid(name),
            _ => return,
        };
        all.push(Hollow { solid, at });
    }

    /// All that can have such boxes.
    pub fn moving(world: &World) -> BTreeSet<Entity> {
        let shapes = world.all::<Collider>().map(|(one, _)| one);
        let drawn = world.all::<crate::Solid>().map(|(one, _)| one);
        shapes.chain(drawn).chain(world.all::<Character>().map(|(one, _)| one)).collect()
    }
    /// The boxes of this entity if it moves. Limbs of a figure that falls are not among them.
    pub fn blocks(world: &World, one: Entity, base: &Base) -> Blocks {
        let walks = world.has::<Character>(one);
        if !walks && above::<Body>(world, one).is_none_or(|body| body.kind == BodyKind::Fixed) {
            return Blocks::default();
        }
        let at = world.global(one);
        let mut all = Vec::new();
        match (drawn(world, one, true), world.get::<Collider>(one)) {
            (Some(shape), _) => boxes(&shape, at, base, &mut all),
            (None, Some(own)) => boxes(&own.shape, placed(&at, own.offset, own.rotation), base, &mut all),
            // This one gets a capsule of its own, and a figure begins at its feet.
            (None, None) if walks => {
                let up = if world.has::<agentengine_animation::Animator>(one) { OWN.y } else { 0. };
                all.push(Block::new(&at, Vec3::new(0., up, 0.), OWN));
            }
            (None, None) => {}
        }
        // Whoever walks looks around with many rays.
        Blocks { all, count: if walks { super::super::bodies::WALKS } else { 1 } }
    }
    fn boxes(shape: &Shape, at: Transform3D, base: &Base, all: &mut Vec<Block>) {
        let upright = |radius: f32, height: f32| (Vec3::ZERO, Vec3::new(radius, height / 2., radius));
        let around = |points: &[Vec3]| {
            let low = points.iter().copied().reduce(Vec3::min).unwrap_or_default();
            let high = points.iter().copied().reduce(Vec3::max).unwrap_or_default();
            ((low + high) * 0.5, (high - low) * 0.5)
        };
        let (middle, half) = match shape {
            Shape::Compound { parts } => {
                return parts
                    .iter()
                    .for_each(|part| boxes(&part.shape, placed(&at, part.offset, part.rotation), base, all));
            }
            Shape::Box { size } => (Vec3::ZERO, *size * 0.5),
            Shape::Ball { radius } => (Vec3::ZERO, Vec3::splat(*radius)),
            Shape::Capsule { radius, height } => upright(*radius, height.max(radius * 2.)),
            Shape::Cylinder { radius, height } | Shape::Cone { radius, height } => upright(*radius, *height),
            Shape::Hull { points } | Shape::Mesh { points, .. } => around(points),
            Shape::Model { name, .. } if !crate::ground::is_land(name) => base.library.solid(name).bounds(),
            Shape::Model { .. } | Shape::Heights { .. } => return,
        };
        all.push(Block::new(&at, middle, half));
    }
    /// Half of the size of the capsule that the physics gives to whoever walks without a collider.
    const OWN: Vec3 = Vec3::new(0.35, 0.9, 0.35);

    /// Whether it has no inside.
    pub fn is_hollow(world: &World, one: Entity) -> bool {
        let is_hollow = |shape: &Shape| {
            matches!(shape, Shape::Mesh { .. } | Shape::Heights { .. } | Shape::Model { hull: false, .. })
        };
        match drawn(world, one, world.has::<Body>(one)) {
            Some(shape) => is_hollow(&shape),
            None => world.get::<Collider>(one).is_some_and(|collider| is_hollow(&collider.shape)),
        }
    }

    /// How far the collider of an entity goes from its middle, before it is scaled.
    fn reach(world: &World, one: Entity, base: &Base) -> f64 {
        if let Some(collider) = world.get::<Collider>(one) {
            return around(&collider.shape, base);
        }
        match drawn(world, one, true) {
            Some(shape) => around(&shape, base),
            // This one gets a capsule of its own.
            None if world.has::<Character>(one) => 0.9,
            None => 0.,
        }
    }

    fn around(shape: &Shape, base: &Base) -> f64 {
        let farthest = |points: &[Vec3]| points.iter().map(|point| point.length()).fold(0., f64::max);
        let round = |radius: f32, height: f32| f64::from(radius).hypot(f64::from(height) / 2.);
        match shape {
            Shape::Box { size } => size.length() / 2.,
            Shape::Ball { radius } => f64::from(*radius),
            Shape::Capsule { radius, height } => f64::from(radius.max(height / 2.)),
            Shape::Cylinder { radius, height } | Shape::Cone { radius, height } => round(*radius, *height),
            Shape::Hull { points } | Shape::Mesh { points, .. } => farthest(points),
            Shape::Heights { .. } => f64::INFINITY,
            Shape::Compound { parts } => {
                parts.iter().map(|part| part.offset.length() + around(&part.shape, base)).fold(0., f64::max)
            }
            // Ground of its own that somebody lets move.
            shape if is_given(shape) => f64::INFINITY,
            Shape::Model { name, .. } => base.library.solid(name).reach,
        }
    }

    /// How many limbs a figure gets when it falls, and how far each goes from its middle: no more than half of the figure.
    fn limbs(world: &World, one: Entity, base: &Base) -> (usize, f64) {
        let count = super::super::bodies::limbs(world, one, base);
        let Some(figure) = world.get::<agentengine_animation::Animator>(one).filter(|_| count > 0) else {
            return (0, 0.);
        };
        let build = world.get::<agentengine_animation::Build>(one).map_or(1., |build| build.height.max(build.width));
        (count, base.library.solid(&figure.model).reach.max(1.) / 2. * build)
    }
}

#[cfg(feature = "physics-flat")]
mod plane {
    use super::*;
    use crate::physics::BodyKind;
    use agentengine_sprite::{Form, Shape2 as Drawn, Tilemap, global2};

    pub fn is_fine(shape: &Shape2) -> bool {
        match shape {
            Shape2::Heights { .. } | Shape2::Line { .. } | Shape2::Mesh { .. } | Shape2::Model { hull: false, .. } => {
                true
            }
            Shape2::Compound { parts } => parts.len() > 1 || parts.iter().any(|part| is_fine(&part.shape)),
            _ => false,
        }
    }

    pub fn place(world: &World, one: Entity) -> Place {
        let is_solid = world.has::<crate::Solid>(one);
        let own = world.get::<Collider2>(one);
        let place = if let Some(map) = world.get::<Tilemap>(one).filter(|_| is_solid || own.is_some()) {
            // At most each tile is a part of its own.
            let count: usize = map.layers.iter().map(|layer| layer.cells.count()).sum();
            even([f64::from(map.tile_size.x.min(map.tile_size.y)), count as f64])
        } else {
            match (world.get::<Drawn>(one).filter(|_| is_solid).map(|drawn| &drawn.form), own) {
                (Some(Form::Polygon(points) | Form::Line { points, .. }), _) => line(points),
                (None, Some(own)) => fine(&own.shape),
                _ => Place::default(),
            }
        };
        let [x, y] = scale(world, one);
        scaled(place, x.min(y))
    }
    fn scale(world: &World, one: Entity) -> [f64; 2] {
        let place = global2(world, one);
        [place.x, place.y].map(|axis| axis.length())
    }

    /// For how many bodies ground counts that a mod has made or moved. Those of the game can lie on it.
    pub fn field(shape: &Shape2) -> usize {
        match shape {
            Shape2::Hull { points } => hull(points),
            // The game has given its points to the physics, and nobody else knows them.
            Shape2::Model { hull: true, .. } => halved(200),
            shape => price(&fine(shape)),
        }
    }
    /// The same for a hull.
    pub fn hull(points: &[Vec2]) -> usize {
        halved(distinct(points.iter().map(|point| point.to_array())))
    }
    /// The same for a map that stays where it is. Tiles of half a metre and more are ground like any other: a body lies on
    /// no more than 64 of them.
    pub fn tiles(world: &World, one: Entity) -> usize {
        let Some([cell, count]) = place(world, one).field else { return 1 };
        let along = super::super::cells::ORDINARY / cell + 1.;
        let near = (along * along).min(count) as usize;
        near.saturating_sub(64).div_ceil(super::super::cells::FREE).max(1)
    }
    /// Whether it has no inside.
    pub fn is_hollow(world: &World, one: Entity) -> bool {
        if let Some(drawn) = world.get::<Drawn>(one).filter(|_| world.has::<crate::Solid>(one)) {
            return matches!(drawn.form, Form::Line { .. });
        }
        world
            .get::<Collider2>(one)
            .is_some_and(|own| !matches!(own.shape, Shape2::Compound { .. }) && is_fine(&own.shape))
    }

    fn fine(shape: &Shape2) -> Place {
        match shape {
            Shape2::Line { points } => line(points),
            Shape2::Mesh { points, triangles } => {
                let point = |at: u32| points.get(at as usize).copied().unwrap_or_default();
                let area = |[a, b, c]: &[u32; 3]| (point(*b) - point(*a)).cross(point(*c) - point(*a)).abs() / 2.;
                halves(triangles.iter().map(area))
            }
            Shape2::Heights { width, heights } => {
                let count = heights.len().saturating_sub(1).max(1);
                even([f64::from(*width).abs() / count as f64, count as f64])
            }
            // The game has given it to the physics, and nobody else knows it.
            Shape2::Model { hull: false, .. } => even([0.5, f64::INFINITY]),
            Shape2::Compound { parts } => {
                let each = |shape: &Shape2| {
                    let reach = around(shape);
                    if is_fine(shape) { fine(shape) } else { squares([2. * reach * reach].into_iter()) }
                };
                parts.iter().map(|part| each(&part.shape)).fold(Place::default(), both)
            }
            _ => Place::default(),
        }
    }
    /// Each part of it as the side of a square.
    fn line(points: &[Vec2]) -> Place {
        let sides = points.windows(2).map(|two| (two[1] - two[0]).length());
        squares(sides.map(|side| side * side))
    }

    pub fn movers(world: &World, one: Entity, all: &mut Vec<Mover>) {
        let body = above::<Body2>(world, one);
        let walks = world.has::<Character2>(one);
        if !walks && body.is_none_or(|body| body.kind == BodyKind::Fixed) {
            return;
        }
        let [x, y] = scale(world, one);
        let way = body.map_or(0., |body| body.velocity.length()) / 60.;
        let count = if walks { super::super::bodies::WALKS } else { 1 };
        all.push(Mover { dimension: 1, side: 2. * reach(world, one) * x.max(y) + way, count });
    }

    fn farthest(points: &[Vec2]) -> f64 {
        points.iter().map(|point| point.length()).fold(0., f64::max)
    }
    fn reach(world: &World, one: Entity) -> f64 {
        let own = world.get::<Collider2>(one);
        if let Some(map) = world.get::<Tilemap>(one).filter(|_| own.is_some() || world.has::<crate::Solid>(one)) {
            let [x, y] = map.tile_size.to_array().map(f64::from);
            let corners = |[left, low, width, height]: [i32; 4]| {
                let (left, low) = (f64::from(left), f64::from(low));
                let side = |a: f64, long: i32, tile: f64| a.abs().max((a + f64::from(long)).abs()) * tile;
                side(left, width, x).hypot(side(low, height, y))
            };
            return map.bounds().map_or(0., corners);
        }
        match (world.get::<Drawn>(one).filter(|_| world.has::<crate::Solid>(one)).map(|drawn| &drawn.form), own) {
            (Some(Form::Rect { size, .. }), _) => size.length() / 2.,
            (Some(Form::Circle { radius }), _) => f64::from(*radius),
            (Some(Form::Capsule { height, radius }), _) => f64::from(radius.max(height / 2.)),
            (Some(Form::Polygon(points) | Form::Line { points, .. }), _) => farthest(points),
            (None, Some(own)) => around(&own.shape),
            (None, None) if world.has::<Character2>(one) => 1.,
            (None, None) => 0.,
        }
    }
    fn around(shape: &Shape2) -> f64 {
        match shape {
            Shape2::Box { size } => size.length() / 2.,
            Shape2::Ball { radius } => f64::from(*radius),
            Shape2::Capsule { radius, height } => f64::from(radius.max(height / 2.)),
            Shape2::Hull { points } | Shape2::Line { points } | Shape2::Mesh { points, .. } => farthest(points),
            Shape2::Heights { .. } | Shape2::Model { .. } => f64::INFINITY,
            Shape2::Compound { parts } => {
                parts.iter().map(|part| part.offset.length() + around(&part.shape)).fold(0., f64::max)
            }
        }
    }
}
