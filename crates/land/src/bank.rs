//! Water and material weights at a surface, whether made from a field or a mesh.
use crate::{Ground, Standing, TerrainLook};
use agentengine_core::{Vec2, Vec3, math::real};
use agentengine_reflect::{Reader, Reflect, Value};

/// Where a material meets still water. All lengths are metres in the world.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default, check = Self::check)]
pub struct Waterline {
    /// World Y of the surface at rest.
    pub level: f32,
    /// From completely wet at the water to dry this far away.
    #[reflect(min = 0.001)]
    pub damp: f32,
    /// Centre along X and Z, only used with `size`.
    pub center: Vec2,
    /// Width and length. Omit for a surface that reaches everywhere.
    pub size: Option<Vec2>,
}

impl Default for Waterline {
    fn default() -> Self {
        Bank::default().waterline()
    }
}

/// A level body of water. Give neighbouring terrains and meshes the same bank to share
/// one transition. All lengths, including the two reaches, are metres in the world.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default, check = Self::check)]
pub struct Bank {
    /// World Y of the water at rest.
    pub level: f32,
    /// From completely wet at the water to dry this far away.
    #[reflect(min = 0.001)]
    pub damp: f32,
    /// From all shore material at the water back to ground this far away.
    #[reflect(min = 0.001)]
    pub shore: f32,
    /// Middle of the water along X and Z. Only needed with `size`.
    pub center: Vec2,
    /// Width and length of the water. Without it the water reaches everywhere.
    pub size: Option<Vec2>,
    /// Read path, shore and cliff from red, green and blue at the vertices of a model.
    /// Alpha is ambient occlusion, 1 in the open.
    /// Leave off for an unpainted mesh. A field always uses its own stamps.
    pub vertex_paint: bool,
}

impl Default for Bank {
    fn default() -> Self {
        Self { level: 0., damp: 0.3, shore: 0.9, center: Vec2::ZERO, size: None, vertex_paint: false }
    }
}

/// One surface at a world point. Its identity and height are `surface.entity` and `surface.at.y`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LandSample {
    pub surface: Standing,
    /// Degrees from level.
    pub slope: f32,
    /// Signed metres to the nearest boundary of the water. None without a bank.
    pub distance: Option<f32>,
    /// Vertical metres of water over this point. Zero outside the water.
    pub depth: f32,
    /// How wet the place is from water alone, from 0 to 1.
    pub moisture: f32,
    /// Painted wear, from 0 to 1.
    pub path: f32,
    /// From 0 under an open sky to 1 under full cover.
    pub shelter: f32,
    /// Ground, path, shore, cliff and peak. Together one, before the fine relief of textures.
    pub weights: [f32; 5],
}

fn smooth(low: f32, high: f32, v: f32) -> f32 {
    let t = ((v - low) / (high - low)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Bank {
    fn check(&self, value: &Value, reader: &mut Reader) {
        self.waterline().check(value, reader);
        if !self.shore.is_finite() {
            reader.within("shore", |r| r.problem("The shore reach must be finite", "Give a distance in metres"));
        }
    }
    /// Use the same transition on a separate surface that touches this bank.
    pub fn waterline(&self) -> Waterline {
        Waterline { level: self.level, damp: self.damp, center: self.center, size: self.size }
    }
    /// Negative inside. Also takes the water's four sides into account when it has a size.
    pub fn distance(&self, at: Vec3) -> f32 {
        self.waterline().distance(at)
    }
    /// 1 in the water, 0 beyond the damp band.
    pub fn moisture(&self, at: Vec3) -> f32 {
        self.waterline().moisture(at)
    }
}

impl Waterline {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if !self.level.is_finite() || !self.center.is_finite() || !self.damp.is_finite() {
            reader.problem(
                "A waterline contains an infinite or undefined number",
                "Give finite coordinates, level and damp distance",
            );
        }
        if self.size.is_some_and(|size| !size.is_finite() || size.x <= 0. || size.y <= 0.) {
            reader.within("size", |r| {
                r.problem(
                    "The water needs a positive width and length",
                    "Give two lengths such as [8, 16] or omit size for an endless plane",
                );
            });
        }
    }

    /// Negative inside. Without bounds this is the vertical offset from the waterline.
    /// With bounds, the water also ends on the four sides, including below the surface.
    pub fn distance(&self, at: Vec3) -> f32 {
        let y = at.y - self.level;
        let Some(size) = self.size else { return y };
        let x = (at.x - self.center.x).abs() - 0.5 * size.x.max(0.);
        let z = (at.z - self.center.y).abs() - 0.5 * size.y.max(0.);
        let outside = Vec3::new(x.max(0.), y.max(0.), z.max(0.));
        outside.length() as f32 + x.max(y).max(z).min(0.)
    }

    /// 1 in the water, 0 beyond the damp band.
    pub fn moisture(&self, at: Vec3) -> f32 {
        1. - smooth(0., self.damp.max(0.001), self.distance(at))
    }
}

impl TerrainLook {
    /// Pass the actual hit on the surface of interest, including its world normal. A bridge and
    /// its bed have separate hits. A mesh can supply the same four paint channels as a field.
    pub fn sample(&self, surface: Standing, shelter: f32) -> LandSample {
        let distance = self.bank.map(|bank| bank.distance(surface.at));
        let y = surface.at.y;
        let (depth, moisture, bank) = match (self.bank, distance) {
            (Some(bank), Some(d)) => (
                if d <= 0. { (bank.level - y).max(0.) } else { 0. },
                1. - smooth(0., bank.damp.max(0.001), d),
                1. - smooth(0., bank.shore.max(0.001), d),
            ),
            _ => (0., 0., self.shore_to.map_or(0., |edge| 1. - smooth(-0.7, 0.7, y - edge))),
        };
        let [path, shore, cliff, peak] = surface.paint.map(|v| v.clamp(0., 1.));
        let [start, end] = self.steep.map(|degrees| real::cosf(degrees.to_radians()));
        let steep = 1. - smooth(end.min(start - 0.001), start, surface.normal.y);
        let cliff = cliff.max(steep * (1. - peak));
        let peak = peak.max(self.peaks_from.map_or(0., |edge| smooth(-2.5, 2.5, y - edge)));
        let shore = shore.max(bank);
        // Paths painted last take precedence, then cliff, peak and shore. Each only takes
        // a fraction of what is left. With no paint or automatic layer it is all ground.
        let stone = (1. - path) * cliff;
        let high = (1. - path) * (1. - cliff);
        let low = high * (1. - peak);
        let weights = [low * (1. - shore), path, low * shore, stone, high * peak];
        LandSample {
            surface,
            slope: surface.slope(),
            distance,
            depth,
            moisture,
            path,
            shelter: shelter.clamp(0., 1.),
            weights,
        }
    }
}

impl Ground {
    /// Project a world point onto this terrain along its own up direction. Includes
    /// the two outermost rows of corners. Outside them there is no surface.
    pub fn sample(&self, at: Vec3, look: &TerrainLook) -> Option<LandSample> {
        let local = self.back * at;
        let (x, z) = (f64::from(local.x), f64::from(local.z));
        let spot = self.field.surface(x, z)?;
        let surface = self.standing(local.x, local.z, spot);
        Some(look.sample(surface, self.field.shelter(x, z)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Around, Field, Landform, Paint, Picture, Placed, Scatter, Stamp, Store, Terrain, Thing};
    use agentengine_world::{Entity, Transform, Types, World};
    use std::sync::Arc;

    struct Empty;
    impl Around for Empty {
        fn picture(&self, _: &str) -> Option<(Arc<Picture>, u64)> {
            None
        }
        fn top(&self, _: &World, _: Entity) -> Option<(Vec2, f32)> {
            None
        }
    }

    #[test]
    fn the_example_bank_reads_and_empty_water_has_a_fix() {
        let guide = include_str!("../README.md").split("```toml").nth(1).unwrap().split("```").next().unwrap();
        let mut scene: Value = agentengine_core::table::parse("bank.toml", guide).unwrap();
        let look: TerrainLook = agentengine_reflect::parse(&scene["terrain_look"]).unwrap();
        assert_eq!(look.bank.unwrap().size, Some(Vec2::new(8., 16.)));
        scene["terrain_look"]["bank"]["size"][0] = Value::from(0);
        let fault = agentengine_reflect::parse::<TerrainLook>(&scene["terrain_look"]).unwrap_err();
        assert!(fault.cause.contains("bank/size") && fault.fix.contains("[8, 16]"));
    }

    #[test]
    fn widening_the_inlet_keeps_the_stones_on_the_far_bank_in_place() {
        let guide = include_str!("../Bank.md").split("```toml").nth(1).unwrap().split("```").next().unwrap();
        let scene: Value = agentengine_core::table::parse("bank.toml", guide).unwrap();
        let bank = &scene["entities"]["bank"];
        let look: TerrainLook = agentengine_reflect::parse(&bank["terrain_look"]).unwrap();
        let land: Terrain = agentengine_reflect::parse(&bank["terrain"]).unwrap();
        let scatter: Scatter = agentengine_reflect::parse(&scene["entities"]["stones"]["scatter"]).unwrap();
        let mut types = Types::new();
        crate::types(&mut types);
        let mut world = World::with_types(types);
        let entity = world.spawn("bank");
        world.with(entity, Transform::default()).with(entity, land).with(entity, look.clone());
        let child = world.spawn("stones");
        world.attach(child, Some(entity)).unwrap();
        world.with(child, Transform::default()).with(child, scatter);
        let stones = |world: &World| {
            let mut store = Store::default();
            let grounds = store.grounds(world, &Empty);
            let ground = grounds.of(entity).unwrap();
            let things = store.things(world, child, &grounds, &Empty).unwrap().what;
            for stone in things.iter() {
                let at = ground.sample(stone.at, &look).unwrap();
                assert!(at.path < 0.6 && at.depth <= 0.201 && at.weights[2] > 0.);
                assert!((0.014..=0.106).contains(&(at.surface.at.y - stone.at.y)));
            }
            things
        };
        let before = stones(&world);
        let east = |all: &[Thing]| all.iter().copied().filter(|one| one.at.x > 0.).collect::<Vec<_>>();
        assert!(!east(&before).is_empty());
        world.get_mut::<Terrain>(entity).unwrap().stamps.push(Stamp::Raise {
            at: Vec2::new(-4.5, 1.),
            radius: 2.5,
            height: -0.65,
        });
        let after = stones(&world);
        assert_ne!(before, after);
        assert_eq!(east(&before), east(&after));
        world.get_mut::<Terrain>(entity).unwrap().stamps.pop();
        assert_eq!(before, stones(&world));
    }

    #[test]
    fn a_dry_deck_above_the_wet_bed_has_its_own_hit() {
        let mut types = Types::new();
        crate::types(&mut types);
        let mut world = World::with_types(types);
        let bed = world.spawn("bed");
        let deck = world.spawn("deck");
        let center = Vec2::new(-8., -12.);
        let origin = Vec3::new(center.x, -2., center.y);
        world.insert(bed, Transform::at(origin));
        world.insert(
            bed,
            Terrain { size: Vec2::splat(16.), kind: Landform::Flat, rough: 0., height: 0., ..Terrain::default() },
        );
        let grounds = Store::default().grounds(&world, &Empty);
        let ground = grounds.of(bed).unwrap();
        let bank = Bank { level: -1.5, center, size: Some(Vec2::new(4., 8.)), ..Bank::default() };
        let look = TerrainLook { bank: Some(bank), ..TerrainLook::default() };
        let top = Standing { entity: deck, at: Vec3::new(center.x, 1., center.y), normal: Vec3::UP, paint: [0.; 4] };
        let below = ground.sample(top.at, &look).unwrap();
        let above = look.sample(top, 0.);
        assert_eq!(below.surface.at, origin);
        assert_eq!((below.surface.entity, below.distance, below.moisture), (bed, Some(-0.5), 1.));
        assert_eq!((above.surface.entity, above.distance, above.moisture), (deck, Some(2.5), 0.));
        assert_eq!((below.depth, above.depth), (0.5, 0.));
        let edge = ground.sample(origin + Vec3::RIGHT * 1.875, &look).unwrap();
        assert_eq!((edge.distance, edge.depth), (Some(-0.125), 0.5));
        let outside = ground.sample(origin + Vec3::RIGHT * 2.125, &look).unwrap();
        assert_eq!((outside.distance, outside.depth), (Some(0.125), 0.));
        assert_eq!((below.weights[2], above.weights[0]), (1., 1.));
        assert_eq!(bank.distance(origin + Vec3::new(5., 4.5, 0.)), 5.);
        assert_eq!(ground.sample(origin + Vec3::RIGHT * 8., &look).unwrap().moisture, 0.);
        assert_eq!(ground.sample(origin + Vec3::RIGHT * 8.01, &look), None);
    }

    #[test]
    fn a_path_an_inlet_and_a_cliff_blend_across_cells_at_three_scales() {
        for scale in [0.125, 1., 8.] {
            let size = Vec2::splat(32. * scale);
            let mut field = Field::new(
                &Terrain { size, cell: scale, kind: Landform::Flat, height: 0., rough: 0., ..Terrain::default() },
                None,
            )
            .unwrap();
            let at = Vec2::new(-5. * scale, -6. * scale);
            field.stamp(&[
                Placed::still(Stamp::Raise { at, radius: 5. * scale, height: -5. * scale }),
                Placed::still(Stamp::Paint { at, radius: scale, paint: Paint::Path, soft: 2. * scale }),
            ]);
            let bank = Bank { level: -4. * scale, shore: scale, damp: scale * 0.5, ..Bank::default() };
            let look = TerrainLook { bank: Some(bank), ..TerrainLook::default() };
            let at = |t: f64| {
                let (x, z) = ((t - 5.) * f64::from(scale), -6. * f64::from(scale));
                let spot = field.surface(x, z).unwrap();
                let standing = Standing {
                    entity: Entity::from_bits(3),
                    at: Vec3::new(x as f32, spot.height, z as f32),
                    normal: spot.normal,
                    paint: spot.paint,
                };
                look.sample(standing, field.shelter(x, z).unwrap())
            };
            let center = at(0.);
            assert_eq!(center.weights, [0., 1., 0., 0., 0.]);
            assert!(center.shelter > 0. && center.moisture == 1.);
            assert!(at(2.5).weights[3] > 0.5);
            assert_eq!(at(8.).weights, [1., 0., 0., 0., 0.]);
            for n in -8..=8 {
                let a = at(f64::from(n) * 0.5 - 1e-5);
                let b = at(f64::from(n) * 0.5 + 1e-5);
                assert!(a.weights.iter().all(|w| (0.0..=1.).contains(w)));
                assert!((a.weights.iter().sum::<f32>() - 1.).abs() < 1e-6);
                assert!(a.weights.iter().zip(b.weights).all(|(u, v)| (u - v).abs() < 0.001));
                assert!((a.moisture - b.moisture).abs() < 0.001);
            }
            assert_eq!(field.shelter(f64::from(size.x), 0.), None);
        }
    }
}
