//! Where things grow: the same places for the same numbers, on every computer.
use crate::field::{Field, Spot};
use crate::noise::{hash, layers, mix, step, unit};
use crate::plants::Plant;
use crate::{Cover, Footprint, Ground, LandSample, Standing, TerrainLook};
use agentengine_core::math::real;
use agentengine_core::{Basis, Color, Quat, Transform3D, Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::Entity;
use std::ops::Range;

#[cfg(test)]
mod tests;

/// Which surfaces suit a species. Each number is a share of its usual density.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Habitat {
    /// On ground, path, shore, cliff and peak, in the order of [`LandSample::weights`].
    #[reflect(min = 0, max = 1)]
    pub layers: [f32; 5],
    /// On dry and fully wet ground. A `terrain_look.bank` supplies the water.
    #[reflect(min = 0, max = 1)]
    pub moisture: [f32; 2],
    /// Under an open sky and in a hollow.
    #[reflect(min = 0, max = 1)]
    pub shelter: [f32; 2],
    /// Prefer slopes that face this way, in degrees from north (-Z) by east (+X).
    pub facing: Option<f32>,
    /// The deepest water it will grow in, in metres.
    #[reflect(min = 0)]
    pub depth: f32,
}

impl Default for Habitat {
    fn default() -> Self {
        Self { layers: [1., 0., 1., 0., 0.], moisture: [1.; 2], shelter: [1.; 2], facing: None, depth: 0. }
    }
}

impl Habitat {
    /// Fraction from 0 to 1. A game can use the same rule on an arbitrary mesh.
    pub fn density(&self, sample: &LandSample) -> f32 {
        if sample.depth > self.depth {
            return 0.;
        }
        let on = self.layers.iter().zip(sample.weights).map(|(a, b)| a * b).sum::<f32>();
        let between = |[a, b]: [f32; 2], t: f32| a + (b - a) * t;
        let mut share = on * between(self.moisture, sample.moisture) * between(self.shelter, sample.shelter);
        if let Some(degrees) = self.facing {
            let normal = sample.surface.normal;
            let (x, z) = real::sincosf(degrees.to_radians());
            // A level patch has no aspect. On a slope, fade out the side that faces away.
            let along = normal.x * x - normal.z * z;
            share *= 1. - step(0., 0.5, -f64::from(along)) as f32;
        }
        share.clamp(0., 1.)
    }
}

/// Which places are good enough.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Limits {
    /// The least and the most slope of the ground in degrees.
    #[reflect(min = 0, max = 90)]
    pub slope: [f32; 2],
    /// Only between these heights above the terrain, such as above the water of a lake.
    pub height: Option<[f32; 2]>,
    /// How many metres it keeps away from painted paths. Also avoids shores without a habitat.
    #[reflect(min = 0)]
    pub paths: f32,
    /// 0 is evenly everywhere, 1 is only in groups with nothing between them.
    #[reflect(min = 0, max = 1)]
    pub clumps: f32,
    /// From one group to the next, in metres.
    #[reflect(min = 0.5)]
    pub clump_width: f32,
    /// Take density from the material weights, moisture and shelter of the ground.
    #[reflect(added)]
    pub habitat: Option<Habitat>,
}

impl Default for Limits {
    fn default() -> Self {
        Self { slope: [0., 38.], height: None, paths: 1., clumps: 0., clump_width: 30., habitat: None }
    }
}

/// Many things over a terrain, or over the plane or box of the same entity: a forest, stones, bushes. On the entity of
/// a terrain, or attached to it, it covers all of that. Elsewhere it takes the terrain below it, and `radius` or `area`
/// say how far it reaches.
///
/// The same numbers always give the same places. For a meadow there is [`Grass`].
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Scatter {
    /// Made in code, if there are no `models` and no `prefabs`.
    pub plant: Plant,
    /// Files below `assets` in place of `plant`, such as `models/oak.glb`. Several are mixed.
    pub models: Vec<String>,
    /// Prefabs in place of `plant`. Each becomes an entity with all that it can do, so not more than 1000.
    /// Their files say `spawned = true`.
    pub prefabs: Vec<String>,
    /// How many there would be on 10 x 10 metres where every place is good.
    #[reflect(min = 0)]
    pub density: f32,
    /// The least distance between two, in metres. It can make them fewer.
    #[reflect(min = 0)]
    pub spacing: f32,
    /// The smallest and the largest, compared to the shape or the file.
    #[reflect(min = 0.001)]
    pub size: [f32; 2],
    /// Each is turned by up to this many degrees.
    #[reflect(min = 0, max = 360)]
    pub turn: f32,
    /// 0 stands upright, 1 stands straight out of the slope.
    #[reflect(min = 0, max = 1)]
    pub lean: f32,
    /// How deep it stands in the ground, in metres.
    pub sink: f32,
    /// How far it reaches from the entity. Without `radius` and `area` it covers all the ground.
    #[reflect(min = 0)]
    pub radius: Option<f32>,
    /// The same as a rectangle, along x and z.
    pub area: Option<Vec2>,
    pub limits: Limits,
    /// Another number is another forest.
    pub seed: u32,
    /// Of leaves in the shade, or of the sides of a stone. Without it the plant decides.
    pub color: Option<Color>,
    /// Of what the light reaches from above.
    pub tops: Option<Color>,
    /// How much the colors differ from one to the next.
    #[reflect(min = 0, max = 1)]
    pub variety: f32,
    /// Snow or sand on everything that looks up: 0 is none, 1 is thick.
    #[reflect(min = 0, max = 1)]
    pub cover: f32,
    pub cover_color: Color,
    /// Tint the foot of each static rock or model with the local soil. False keeps the original colours.
    #[reflect(added)]
    pub blend: Option<bool>,
    /// Stops bodies, and walkers go around it. Without it trees, rocks and models do and ground cover does not.
    pub solid: Option<bool>,
    /// How much it moves in the [`Wind`](crate::Wind). Without it plants do, and rocks and models do not.
    #[reflect(min = 0)]
    pub sway: Option<f32>,
    /// Where it has vanished, in metres from the eye. 0 is never.
    #[reflect(min = 0)]
    pub distance: f32,
    /// Flat triangles with one shade each.
    pub faceted: bool,
    pub shadow: bool,
    /// Fraction of light that passes through leaves. Without it, 0.35 for plants and 0 for models and rocks.
    #[reflect(added, min = 0, max = 1)]
    pub through: Option<f32>,
    /// How much neighbours share an age and therefore a size. Groups follow `limits.clump_width`.
    #[reflect(added, min = 0, max = 1)]
    pub ages: f32,
    /// Check the support around a prop before spacing it, then apply `sink`.
    #[reflect(added)]
    pub support: Option<Footprint>,
    /// Forked trunks and clusters of cutout leaves for trees and bushes. Overrides `sky.foliage`.
    #[reflect(added)]
    pub natural: Option<bool>,
}

impl Default for Scatter {
    fn default() -> Self {
        Self {
            plant: Plant::Tree,
            models: Vec::new(),
            prefabs: Vec::new(),
            density: 1.,
            spacing: 2.,
            size: [0.8, 1.25],
            turn: 360.,
            lean: 0.,
            sink: 0.,
            radius: None,
            area: None,
            limits: Limits::default(),
            seed: 0,
            color: None,
            tops: None,
            variety: 0.4,
            cover: 0.,
            cover_color: Color::rgb(0.95, 0.97, 1.),
            blend: None,
            solid: None,
            sway: None,
            distance: 0.,
            faceted: false,
            shadow: true,
            through: None,
            ages: 0.,
            support: None,
            natural: None,
        }
    }
}

impl Scatter {
    pub fn is_solid(&self) -> bool {
        self.prefabs.is_empty() && self.solid.unwrap_or_else(|| !self.models.is_empty() || self.plant.is_solid())
    }
    /// How many different things it places.
    pub fn kinds(&self) -> u32 {
        let own = if self.models.is_empty() { crate::plants::FORMS as usize } else { self.models.len() };
        (if self.prefabs.is_empty() { own } else { self.prefabs.len() }) as u32
    }
}

/// Fine shading and bending for grass seen close up. All amounts run from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Blade {
    /// Fraction of light that comes through the thin part of a blade.
    #[reflect(min = 0, max = 1)]
    pub through: f32,
    /// How much of the skylight the neighbouring blades hide at the root.
    #[reflect(min = 0, max = 1)]
    pub root_shade: f32,
    /// Strength of the broad highlight along a blade.
    #[reflect(min = 0, max = 1)]
    pub shine: f32,
    /// Resistance to the wind. 1 holds still, even in a gust.
    #[reflect(min = 0, max = 1)]
    pub stiffness: f32,
    /// Draw nearby roots together in small tufts. 0 leaves each blade on its own.
    #[reflect(added, min = 0, max = 1)]
    pub tufts: f32,
}

impl Default for Blade {
    fn default() -> Self {
        Self { through: 0.22, root_shade: 0.65, shine: 0.18, stiffness: 0.25, tufts: 0. }
    }
}

/// A meadow with one entity: blades of grass and flowers, made in code, that move in the [`Wind`](crate::Wind) and give
/// way to whoever walks through them. It covers the ground as [`Scatter`] does, and it is not solid.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Grass {
    /// Of a blade, in metres.
    #[reflect(min = 0.01)]
    pub height: f32,
    /// Of a blade at its root, in metres.
    #[reflect(min = 0.001)]
    pub width: f32,
    /// Blades on a square metre near the eye. Further away there are fewer and wider ones.
    #[reflect(min = 0)]
    pub density: f32,
    /// At the root. Without it the color of the ground, if that is a terrain with a look.
    pub color: Option<Color>,
    pub tips: Option<Color>,
    /// How much of the meadow has gone dry, in large soft spots.
    #[reflect(min = 0, max = 1)]
    pub dry: f32,
    pub dry_color: Color,
    /// Flowers on a square metre.
    #[reflect(min = 0)]
    pub flowers: f32,
    /// Each flower has one of these.
    pub flower_colors: Vec<Color>,
    /// How far it reaches from the entity. Without `radius` and `area` it covers all the ground.
    #[reflect(min = 0)]
    pub radius: Option<f32>,
    pub area: Option<Vec2>,
    pub limits: Limits,
    pub seed: u32,
    /// Where it has vanished, in metres from the eye.
    #[reflect(min = 1)]
    pub distance: f32,
    /// Blade lighting, gusts in world space and gradual thinning at a distance.
    #[reflect(added)]
    pub blade: Option<Blade>,
}

impl Default for Grass {
    fn default() -> Self {
        Self {
            height: 0.36,
            width: 0.026,
            density: 160.,
            color: None,
            tips: None,
            dry: 0.25,
            dry_color: Color::hex(0xc2b45eff),
            flowers: 0.,
            flower_colors: [0xf7f3e8ff, 0xf2c14eff, 0xd96c8aff, 0x8a7fd6ff].map(Color::hex).into(),
            radius: None,
            area: None,
            limits: Limits { slope: [0., 34.], paths: 0.1, clumps: 0.15, ..Limits::default() },
            seed: 0,
            distance: 90.,
            blade: None,
        }
    }
}

/// Nothing is scattered here: room for a house or a view. It counts from its entity, for all [`Scatter`] and
/// [`Grass`], or only for that on the entities it names.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Clearing {
    #[reflect(min = 0)]
    pub radius: f32,
    /// Along x and z, for a place with corners instead.
    pub size: Option<Vec2>,
    /// How ragged its edge is, in metres.
    #[reflect(min = 0)]
    pub soft: f32,
    /// The names of the entities whose plants stay away. Empty is all.
    pub of: Vec<String>,
}

impl Default for Clearing {
    fn default() -> Self {
        Self { radius: 8., size: None, soft: 1.5, of: Vec::new() }
    }
}

/// How the air moves, for [`Grass`] and [`Scatter`]. The first one of a world counts, and without one there is a light
/// breeze.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Wind {
    /// Where it blows to, around from north (-Z) by east (+X), in degrees.
    pub toward: f32,
    /// 0 is still, 1 is a storm.
    #[reflect(min = 0, max = 2)]
    pub strength: f32,
    /// How uneven it is.
    #[reflect(min = 0, max = 1)]
    pub gusts: f32,
}

impl Default for Wind {
    fn default() -> Self {
        Self { toward: 65., strength: 0.3, gusts: 0.5 }
    }
}

impl Wind {
    /// Unit direction in the world, even when there is no wind.
    pub fn direction(&self) -> Vec3 {
        let (east, north) = real::sincosf(self.toward.to_radians());
        Vec3::new(east, 0., -north)
    }

    /// Multiply `strength` by this for the broad gust at a place and time. As in `blown` in the
    /// land shader, before the small flutter of each leaf.
    pub fn gust(&self, at: Vec3, seconds: f64) -> f32 {
        let along = self.direction();
        let place = at.dot(along) - seconds * (2. + 6. * f64::from(self.strength));
        let side = at.dot(Vec3::new(-along.z, 0., along.x));
        let wave = 0.5 + 0.5 * real::sin(place * 0.21 + 1.7 * real::sin(side * 0.11 + seconds * 0.13));
        mix(0.65, wave * wave * 1.5 + 0.12, self.gusts.into()) as f32
    }
}

/// A place that a rule reaches: a clearing, or where a scatter grows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    /// From the ground to the zone, both seen from above.
    pub to: [[f64; 2]; 3],
    /// Its middle on the ground, and how far it reaches there in any direction.
    pub middle: [f64; 2],
    pub reach: f64,
    pub radius: f64,
    pub half: Option<[f64; 2]>,
    pub soft: f64,
}

impl Zone {
    /// Project the tile box onto both axes of the clearing. Even the most
    /// ragged edge cannot reach beyond three times its softness.
    pub(crate) fn reaches(&self, size: Vec2) -> bool {
        let [right, down, center] = self.to;
        let half = self.half.unwrap_or([self.radius; 2]);
        (0..2).all(|i| {
            let extent = (right[i].abs() * f64::from(size.x) + down[i].abs() * f64::from(size.y)) * 0.5;
            center[i].abs() <= extent + half[i] + self.soft * 3.
        })
    }

    /// Metres to its edge. Below 0 is inside.
    pub fn away(&self, x: f64, z: f64) -> f64 {
        let [right, down, at] = self.to;
        let (u, v) = (right[0] * x + down[0] * z + at[0], right[1] * x + down[1] * z + at[1]);
        match self.half {
            Some([wide, long]) => {
                let (u, v) = (u.abs() - wide, v.abs() - long);
                let out = (u.max(0.) * u.max(0.) + v.max(0.) * v.max(0.)).sqrt();
                out + u.max(v).min(0.)
            }
            None => (u * u + v * v).sqrt() - self.radius,
        }
    }
}

/// What something grows on, seen from its middle.
#[derive(Clone, Copy, Debug)]
pub enum Floor<'a> {
    Land(&'a Field),
    /// A field with the transform and material weights of its terrain.
    Terrain {
        ground: &'a Ground,
        look: &'a TerrainLook,
    },
    /// Level, this many metres along x and z.
    Level(Vec2),
}

impl Floor<'_> {
    pub fn size(&self) -> Vec2 {
        match self {
            Self::Land(field) => field.size,
            Self::Terrain { ground, .. } => ground.field.size,
            Self::Level(size) => *size,
        }
    }
    pub fn spot(&self, x: f64, z: f64) -> Option<Spot> {
        match self {
            Self::Land(field) => field.spot(x, z),
            Self::Terrain { ground, .. } => ground.field.surface(x, z),
            Self::Level(size) => (x.abs() * 2. <= size.x.into() && z.abs() * 2. <= size.y.into()).then_some(Spot {
                height: 0.,
                normal: Vec3::UP,
                paint: [0.; 4],
            }),
        }
    }
}

/// All that decides whether a place is good.
pub struct Rules<'a> {
    pub floor: Floor<'a>,
    pub limits: &'a Limits,
    pub seed: u32,
    /// Where it grows, if not everywhere.
    pub zone: Option<Zone>,
    pub clearings: &'a [Zone],
}

impl Rules<'_> {
    /// From 0, nothing grows here, to 1.
    pub fn good(&self, x: f64, z: f64) -> (f64, Option<Spot>) {
        let (share, spot, _) = self.growth(x, z);
        (share, spot)
    }

    /// Suitability, the spot on which a plant stands and the water available to it.
    fn growth(&self, x: f64, z: f64) -> (f64, Option<Spot>, f32) {
        let (good, spot) = self.allowed(x, z);
        let (Some(habitat), Some(spot)) = (self.limits.habitat, spot) else { return (good, spot, 0.) };
        let sample = match self.floor {
            Floor::Terrain { ground, look } => {
                let surface = ground.standing(x as f32, z as f32, spot);
                let shelter = if habitat.shelter[0] == habitat.shelter[1] {
                    0.
                } else {
                    ground.field.shelter(x, z).unwrap_or(0.)
                };
                look.sample(surface, shelter)
            }
            _ => {
                let at = Vec3::new(x as f32, spot.height, z as f32);
                let surface = Standing { entity: Entity::from_bits(0), at, normal: spot.normal, paint: spot.paint };
                TerrainLook::default().sample(surface, 0.)
            }
        };
        (good * f64::from(habitat.density(&sample)), Some(spot), sample.moisture)
    }

    fn allowed(&self, x: f64, z: f64) -> (f64, Option<Spot>) {
        let Some(spot) = self.floor.spot(x, z) else { return (0., None) };
        let ragged = |soft: f64| if soft > 0. { soft * layers(9011, [x / 2.5, z / 2.5], 2, 0.5) } else { 0. };
        if let Some(zone) = &self.zone
            && zone.away(x, z) + ragged(zone.soft) > 0.
        {
            return (0., None);
        }
        if self.clearings.iter().any(|zone| zone.away(x, z) + ragged(zone.soft) < 0.) {
            return (0., None);
        }
        let limits = self.limits;
        if let Some([low, high]) = limits.height
            && !(low..=high).contains(&spot.height)
        {
            return (0., None);
        }
        let slope = spot.slope();
        if slope < limits.slope[0] - 0.01 || slope > limits.slope[1] {
            return (0., None);
        }
        let mut good = 1.;
        if limits.paths > 0. && !matches!(self.floor, Floor::Level(_)) {
            // A habitat can favour a shore while keeping away from a path.
            let worn =
                |spot: Spot| if limits.habitat.is_some() { spot.paint[0] } else { spot.paint[0].max(spot.paint[1]) };
            let mut most = worn(spot);
            let away = f64::from(limits.paths);
            if away > 0.3 {
                const AROUND: [[f64; 2]; 8] =
                    [[1., 0.], [0.7, 0.7], [0., 1.], [-0.7, 0.7], [-1., 0.], [-0.7, -0.7], [0., -1.], [0.7, -0.7]];
                for [a, b] in AROUND {
                    most = most.max(self.floor.spot(x + a * away, z + b * away).map_or(0., worn));
                }
            }
            good *= 1. - step(0.25, 0.6, most.into());
        }
        if limits.clumps > 0. {
            let wide = f64::from(limits.clump_width);
            let group = layers(self.seed.wrapping_add(33), [x / wide, z / wide], 3, 0.5);
            good *= mix(1., step(-0.05, 0.3, group), limits.clumps.into());
        }
        (good, Some(spot))
    }
}

/// One tree or stone, seen from the ground that it stands on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thing {
    pub at: Vec3,
    pub rotation: Quat,
    pub size: f32,
    /// Which form, model or prefab.
    pub kind: u32,
    /// From 0 to 1, for its color.
    pub chance: [f32; 2],
}

impl Thing {
    pub fn place(&self) -> Transform3D {
        Transform3D { basis: Basis::from(self.rotation).scaled(Vec3::splat(self.size)), origin: self.at }
    }
}

/// The most things of one scatter.
pub const MOST_THINGS: usize = 200_000;

/// How many a scatter would place where every place is good.
pub fn expected(scatter: &Scatter, size: Vec2) -> f64 {
    let all = f64::from(size.x) * f64::from(size.y);
    let own = scatter.area.map(|area| f64::from(area.x) * f64::from(area.y));
    let own = own.or_else(|| scatter.radius.map(|radius| f64::from(radius) * f64::from(radius) * 3.142));
    own.map_or(all, |own| own.min(all)) * f64::from(scatter.density) / 100.
}

/// The most squares of a grid that one scatter looks at. Only a long and narrow one has many more than things. So many
/// take 0.2 to 0.3 seconds on the 18 cores of an M5 Pro, for a strip of 2 metres across a terrain of 2 kilometres. Only
/// good places are kept, so they need no memory: all of that trial, with the terrain, stayed below 90 MB.
pub const MOST_SQUARES: u64 = 1 << 27;

/// A grid with one thing somewhere in each square.
struct Squares {
    side: f64,
    /// Only those that a zone can reach.
    across: Range<i32>,
    lines: Range<i32>,
}

impl Squares {
    fn new(side: f64, size: Vec2, zone: Option<&Zone>) -> Self {
        let range = |n: usize, long: f32| {
            let count = (f64::from(long) / side).ceil() as i32;
            let Some(zone) = zone else { return 0..count };
            let corner = -f64::from(long) / 2.;
            let square = |way: f64| (zone.middle[n] + way * (zone.reach + zone.soft) - corner) / side;
            (square(-1.).floor() as i32).clamp(0, count)..(square(1.).ceil() as i32).clamp(0, count)
        };
        Self { side, across: range(0, size.x), lines: range(1, size.y) }
    }
    /// Lines and squares in them, in order, for one thread each.
    fn parts(&self) -> Vec<[Range<i32>; 2]> {
        let cut = |all: &Range<i32>, long: usize| -> Vec<Range<i32>> {
            all.clone().step_by(long).map(|from| from..all.end.min(from.saturating_add(long as i32))).collect()
        };
        let long = self.lines.len().div_ceil(4096).max(1);
        // Several lines stay whole, or their places would not be in order.
        let across = if long == 1 { cut(&self.across, 1 << 16) } else { vec![self.across.clone()] };
        cut(&self.lines, long).into_iter().flat_map(|j| across.iter().map(move |i| [j.clone(), i.clone()])).collect()
    }
    fn count(&self) -> u64 {
        self.across.len() as u64 * self.lines.len() as u64
    }
    /// For so many things as the scatter asks for. `None` where nothing can stand.
    fn wanted(scatter: &Scatter, size: Vec2, zone: Option<&Zone>) -> Option<Self> {
        // An area can have a side below 0, and there is no land without an end.
        if !(size.is_finite() && size.x > 0. && size.y > 0.) {
            return None;
        }
        let share = (MOST_THINGS as f64 * 0.9 / expected(scatter, size).max(1.)).min(1.);
        let density = f64::from(scatter.density) / 100. * share;
        (density > 0.).then(|| Self::new(1. / density.sqrt(), size, zone))
    }
    /// Wider squares until there are not too many. A long and narrow area has few things in many squares.
    fn bounded(mut self, size: Vec2, zone: Option<&Zone>) -> Self {
        while self.count() > MOST_SQUARES {
            self = Self::new(self.side * 1.5, size, zone);
        }
        self
    }
}

/// How many squares the grid of a scatter would have. Above [`MOST_SQUARES`] its things are further apart.
pub fn squares(scatter: &Scatter, rules: &Rules) -> u64 {
    Squares::wanted(scatter, rules.floor.size(), rules.zone.as_ref()).map_or(0, |squares| squares.count())
}

/// A square with a good place, by its line and its number there.
type Place = ([i32; 2], Spot);

/// The places at most `reach` squares away to each side, of all in their order. It goes from place to place and not from
/// square to square, so the widest reach finds each of them once.
fn near(good: &[Place], [j, i]: [i32; 2], reach: i32) -> impl Iterator<Item = &Place> {
    let (first, last) = (i.saturating_sub(reach), i.saturating_add(reach));
    let from = move |line: i32| good.partition_point(|(square, _)| *square < [line, first]);
    let mut next = from(j.saturating_sub(reach));
    std::iter::from_fn(move || {
        loop {
            let place = good.get(next).filter(|([line, _], _)| *line <= j.saturating_add(reach))?;
            let [line, at] = place.0;
            if at < first {
                next = from(line);
            } else if at > last {
                next = from(line + 1);
            } else {
                next += 1;
                return Some(place);
            }
        }
    })
}

/// The places of all things, row after row.
pub fn places(scatter: &Scatter, rules: &Rules) -> Vec<Thing> {
    let (size, zone) = (rules.floor.size(), rules.zone.as_ref());
    let Some(squares) = Squares::wanted(scatter, size, zone) else { return Vec::new() };
    let squares = squares.bounded(size, zone);
    let side = squares.side;
    let seed = scatter.seed.wrapping_mul(7919).wrapping_add(17);
    let corner = [-f64::from(size.x) / 2., -f64::from(size.y) / 2.];
    let at = |i: i32, j: i32| {
        [
            corner[0] + (f64::from(i) + unit(seed, i, j, 1)) * side,
            corner[1] + (f64::from(j) + unit(seed, i, j, 2)) * side,
        ]
    };
    let size_at = |i, j, x: f64, z: f64| {
        let mut age = unit(seed, i, j, 11) * unit(seed, i, j, 14).max(0.35);
        if scatter.ages > 0. {
            let wide = f64::from(rules.limits.clump_width.max(0.5));
            let group = layers(seed.wrapping_add(521), [x / wide, z / wide], 2, 0.5);
            age = mix(age, step(-0.45, 0.45, group), scatter.ages.into());
        }
        mix(scatter.size[0].into(), scatter.size[1].into(), age) as f32
    };
    let up = |normal: Vec3| {
        if scatter.lean > 0. && normal.y < 0.9999 {
            (Vec3::UP * (1. - f64::from(scatter.lean)) + normal * f64::from(scatter.lean)).normalized()
        } else {
            Vec3::UP
        }
    };
    // Only the good ones are kept, so the memory follows the things and not the squares.
    let good = crate::grounds::rows(&squares.parts(), |[lines, across]| {
        let one = |j: i32, i: i32| {
            let [x, z] = at(i, j);
            let (good, spot) = rules.good(x, z);
            let mut spot = spot.filter(|_| good > unit(seed, i, j, 3))?;
            // An unsupported candidate must not crowd out a neighbour that has good footing.
            if let Some(foot) = scatter.support {
                let size = size_at(i, j, x, z);
                spot.height = foot.base(spot.height, up(spot.normal), size, |dx, dz| {
                    let (share, spot) = rules.good(x + dx, z + dz);
                    spot.filter(|_| share > 0.).map(|spot| spot.height)
                })?;
            }
            Some(([j, i], spot))
        };
        lines.clone().flat_map(|j| across.clone().filter_map(move |i| one(j, i))).collect::<Vec<Place>>()
    });
    let good = good.concat();
    let spacing = f64::from(scatter.spacing);
    let reach = ((spacing / side).ceil() as i32).max(0);
    let kinds = scatter.kinds().max(1);
    let parts: Vec<&[Place]> = good.chunks(256).collect();
    let made = crate::grounds::rows(&parts, |part| {
        let mut line = Vec::new();
        for &([j, i], spot) in *part {
            let [x, z] = at(i, j);
            let rank = (hash(seed.wrapping_add(4), i, j), i, j);
            // Of two that are too close the one with the higher number stays.
            let crowded = near(&good, [j, i], reach).any(|&([b, a], _)| {
                (hash(seed.wrapping_add(4), a, b), a, b) > rank && {
                    let [u, v] = at(a, b);
                    (u - x) * (u - x) + (v - z) * (v - z) < spacing * spacing
                }
            });
            if crowded {
                continue;
            }
            let chance = |which: u32| unit(seed, i, j, 10 + which);
            let turn = Quat::from_axis_angle(Vec3::UP, chance(0) * f64::from(scatter.turn).to_radians());
            let lean = if scatter.lean > 0. && spot.normal.y < 0.9999 {
                Quat::from_vectors(Vec3::UP, up(spot.normal))
            } else {
                Quat::IDENTITY
            };
            line.push(Thing {
                at: Vec3::new(x as f32, spot.height - scatter.sink, z as f32),
                rotation: (lean * turn).normalized(),
                size: size_at(i, j, x, z),
                kind: (chance(2) * f64::from(kinds)) as u32 % kinds,
                chance: [chance(3) as f32, chance(5) as f32],
            });
        }
        line
    });
    made.into_iter().flatten().collect()
}

/// How much grass there is, in rows from north to south.
pub fn cover(rules: &Rules) -> Cover {
    let size = rules.floor.size();
    let habitat = rules.limits.habitat.is_some();
    let bank = habitat && matches!(rules.floor, Floor::Terrain { look, .. } if look.bank.is_some());
    let rate = if habitat { 4. } else { 1. };
    let count = |side: f32| ((side * rate).ceil() as u32).clamp(1, 1024);
    let (columns, rows) = (count(size.x), count(size.y));
    let lines: Vec<u32> = (0..rows).collect();
    let made = crate::grounds::rows(&lines, |j| {
        let z = ((f64::from(*j) + 0.5) / f64::from(rows) - 0.5) * f64::from(size.y);
        let mut bytes = Vec::with_capacity(columns as usize);
        let mut moisture = Vec::with_capacity(if bank { columns as usize } else { 0 });
        for i in 0..columns {
            let x = ((f64::from(i) + 0.5) / f64::from(columns) - 0.5) * f64::from(size.x);
            let (share, _, wet) = rules.growth(x, z);
            bytes.push((share * 255.).round() as u8);
            if bank {
                moisture.push((wet * 255.).round() as u8);
            }
        }
        (bytes, moisture)
    });
    let mut cover = Cover { columns, ..Cover::default() };
    for (bytes, moisture) in made {
        cover.bytes.extend(bytes);
        cover.moisture.extend(moisture);
    }
    cover
}
