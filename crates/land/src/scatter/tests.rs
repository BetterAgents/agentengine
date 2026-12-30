use super::*;
use crate::{Around, Bank, Landform, Paint, Picture, Stamp, Store, Terrain};
use agentengine_world::{Transform, Types, World};
use std::sync::Arc;

#[test]
fn the_field_in_the_guide_has_grass_and_two_soft_species() {
    let example = include_str!("../../Plants.md").split("```toml").nth(1).unwrap().split("```").next().unwrap();
    let scene: agentengine_reflect::Value = agentengine_core::table::parse("field.toml", example).unwrap();
    let entities = &scene["entities"];
    let mut reader = agentengine_reflect::Reader::strict();
    let grass = Grass::from_value(&entities["field"]["grass"], &mut reader).unwrap();
    assert_eq!(grass.blade, Some(Blade::default()));
    for name in ["ferns", "sedges"] {
        let scatter = Scatter::from_value(&entities[name]["scatter"], &mut reader).unwrap();
        assert!(!scatter.is_solid() && scatter.limits.habitat.is_some());
    }
    assert!(reader.take_problems().is_empty());
}

struct Files;
impl Around for Files {
    fn picture(&self, _: &str) -> Option<(Arc<Picture>, u64)> {
        None
    }
    fn top(&self, _: &World, _: Entity) -> Option<(Vec2, f32)> {
        None
    }
}

fn floor() -> Terrain {
    Terrain { kind: Landform::Flat, rough: 0., size: Vec2::splat(8.), ..Terrain::default() }
}

#[test]
fn habitats_follow_the_world_even_where_tiles_share_one_field() {
    let mut types = Types::new();
    crate::types(&mut types);
    let mut world = World::with_types(types);
    let mut store = Store::default();
    let bank = Bank { level: 1., damp: 0.5, ..Bank::default() };
    let looks = TerrainLook { bank: Some(bank), ..TerrainLook::default() };
    let habitat = Habitat { moisture: [0., 1.], ..Habitat::default() };
    let limits = Limits { habitat: Some(habitat), ..Limits::default() };
    let grass = Grass { limits: limits.clone(), ..Grass::default() };
    let fern = Scatter { limits, plant: Plant::Fern, density: 100., spacing: 0., ..Scatter::default() };
    let [low, high] = [("low", 1.), ("high", 2.)].map(|(name, height)| {
        let entity = world.spawn(name);
        world
            .with(entity, Transform::at(Vec3::new(-8., height, 2.)))
            .with(entity, floor())
            .with(entity, looks.clone())
            .with(entity, grass.clone())
            .with(entity, fern.clone());
        entity
    });
    let grounds = store.grounds(&world, &Files);
    let a = store.cover(&world, low, &grounds, &Files).unwrap();
    let b = store.cover(&world, high, &grounds, &Files).unwrap();
    assert_eq!((a.terrain, b.terrain), (Some(low), Some(high)));
    assert!(Arc::ptr_eq(a.ground.as_ref().unwrap(), b.ground.as_ref().unwrap()));
    assert_eq!(a.what.columns, 32);
    assert_eq!(a.what.bytes, vec![255; 1024]);
    assert_eq!(a.what.moisture, a.what.bytes);
    assert_eq!(b.what.bytes, vec![0; 1024]);
    let plants = store.things(&world, low, &grounds, &Files).unwrap().what;
    assert_eq!(plants.len(), 64);
    assert!(store.things(&world, high, &grounds, &Files).unwrap().what.is_empty());
    // Only a change to the water or the ground moves the mask or the ferns.
    world.get_mut::<TerrainLook>(low).unwrap().ground.color = Some(Color::BLACK);
    assert!(Arc::ptr_eq(&a.what, &store.cover(&world, low, &grounds, &Files).unwrap().what));
    world.get_mut::<TerrainLook>(low).unwrap().bank.as_mut().unwrap().level = 0.75;
    let half = store.cover(&world, low, &grounds, &Files).unwrap();
    assert_eq!(half.what.bytes, vec![128; 1024]);
    let fewer = store.things(&world, low, &grounds, &Files).unwrap().what;
    assert!(!fewer.is_empty() && fewer.len() < plants.len());
    assert!(fewer.iter().all(|one| plants.contains(one)));
    world.get_mut::<Transform>(low).unwrap().position.y = 0.5;
    let grounds = store.grounds(&world, &Files);
    let below = store.cover(&world, low, &grounds, &Files).unwrap();
    assert!(below.what.bytes.iter().all(|&v| v == 0));
}

#[test]
fn a_path_edit_only_changes_its_own_plants() {
    let mut types = Types::new();
    crate::types(&mut types);
    let mut world = World::with_types(types);
    let entity = world.spawn("floor");
    let limits = Limits { paths: 0., habitat: Some(Habitat::default()), ..Limits::default() };
    let scatter = Scatter { limits, plant: Plant::Sedge, density: 250., spacing: 0.3, ..Scatter::default() };
    world.with(entity, Transform::default()).with(entity, floor()).with(entity, scatter);
    let mut store = Store::default();
    let mut things = |world: &World| {
        let grounds = store.grounds(world, &Files);
        store.things(world, entity, &grounds, &Files).unwrap().what
    };
    let before = things(&world);
    world.get_mut::<Terrain>(entity).unwrap().stamps.push(Stamp::Path {
        points: vec![Vec2::new(-2., -4.), Vec2::new(-2., 4.)],
        width: 1.5,
        soft: 0.2,
        depth: 0.,
        paint: Paint::Path,
    });
    let after = things(&world);
    assert!(after.len() < before.len());
    assert!(after.iter().all(|one| (one.at.x + 2.).abs() > 0.5));
    let other = |all: &[Thing]| all.iter().copied().filter(|one| one.at.x > 0.).collect::<Vec<_>>();
    assert_eq!(other(&before), other(&after));
    assert_eq!(things(&world), after);
}

#[test]
fn the_same_density_rule_works_on_a_mesh() {
    let look = TerrainLook { bank: Some(Bank::default()), steep: [75., 85.], ..TerrainLook::default() };
    let mut hit = Standing {
        entity: Entity::from_bits(3),
        at: Vec3::new(-5., -0.02, 3.),
        normal: Vec3::new(0.6, 0.8, 0.),
        paint: [0.; 4],
    };
    let mut wet = Habitat { shelter: [0., 1.], facing: Some(90.), ..Habitat::default() };
    assert_eq!(wet.density(&look.sample(hit, 1.)), 0.);
    wet.depth = 0.05;
    assert_eq!(wet.density(&look.sample(hit, 0.75)), 0.75);
    hit.normal.x = -0.6;
    assert_eq!(wet.density(&look.sample(hit, 1.)), 0.);
    hit.normal = Vec3::UP;
    hit.paint[Paint::Cliff.index()] = 0.6;
    assert!((wet.density(&look.sample(hit, 0.5)) - 0.2).abs() < 1e-6);
    // At the edge of a deep pond the closest shore is only a centimetre away.
    let look = TerrainLook { bank: Some(Bank { size: Some(Vec2::splat(10.)), ..Bank::default() }), ..look };
    hit.at = Vec3::new(4.99, -2., 0.);
    let sample = look.sample(hit, 1.);
    assert!(sample.distance.unwrap().abs() < wet.depth);
    assert_eq!(wet.density(&sample), 0.);
    hit.at.x = 5.01;
    assert!(wet.density(&look.sample(hit, 1.)) > 0.);
}

#[test]
fn old_meadows_keep_their_cover_and_save_shape() {
    let grass = Grass::default();
    let rules = Rules {
        floor: Floor::Level(Vec2::new(5., 3.)),
        limits: &Limits::default(),
        seed: 2,
        zone: None,
        clearings: &[],
    };
    let mask = cover(&rules);
    assert_eq!(mask, Cover { columns: 5, bytes: vec![255; 15], moisture: vec![] });
    let limits = Limits { habitat: Some(Habitat::default()), ..Limits::default() };
    let dry = cover(&Rules { limits: &limits, ..rules });
    assert_eq!(dry, Cover { columns: 20, bytes: vec![255; 240], moisture: vec![] });
    assert!(grass.to_save().get("blade").is_none());
    assert!(grass.limits.to_save().get("habitat").is_none());
    assert!(Scatter::default().to_save().get("through").is_none());
}

#[test]
fn grouped_sizes_and_footprint_checks_keep_the_same_candidates() {
    let floor = Floor::Level(Vec2::splat(8.));
    let limits = Limits { clump_width: 3., ..Limits::default() };
    let rules = Rules { floor, limits: &limits, seed: 4, zone: None, clearings: &[] };
    let mut scatter = Scatter { plant: Plant::Rock, size: [0.5, 2.], spacing: 0., density: 200., ..Scatter::default() };
    let plain = places(&scatter, &rules);
    scatter.ages = 1.;
    let groups = places(&scatter, &rules);
    assert_eq!(groups.len(), plain.len());
    assert!(groups.iter().zip(&plain).all(|(a, b)| a.at == b.at && a.kind == b.kind));
    assert!(groups.iter().zip(&plain).any(|(a, b)| (a.size - b.size).abs() > 0.4));
    let foot = Footprint { radius: 0.45, tolerance: 0. };
    scatter.support = Some(foot);
    let checked = places(&scatter, &rules);
    assert!(checked.len() < plain.len() && !checked.is_empty());
    let fits = |one: &Thing| one.at.x.abs().max(one.at.z.abs()) + one.size * foot.radius <= 4.;
    assert_eq!(checked, groups.into_iter().filter(fits).collect::<Vec<_>>());
}

#[test]
fn the_broad_gust_crosses_a_field_in_the_wind_direction() {
    let wind = Wind { toward: 90., strength: 0.5, gusts: 1. };
    let at = Vec3::new(-5., 0., 0.);
    assert!((wind.direction() - Vec3::RIGHT).length() < 1e-6);
    let here = wind.gust(at, 0.);
    let later = wind.gust(at + Vec3::RIGHT * 5., 1.);
    assert!((later - here).abs() < 0.02);
    assert!((wind.gust(at, 1.) - here).abs() > 0.001);
    assert_eq!(Wind { gusts: 0., ..wind }.gust(at, 10.), 0.65);
}

#[test]
fn natural_changes_no_placement_or_collision() {
    let mut wood = Scatter { density: 16., seed: 37, ..Scatter::default() };
    let floor = Floor::Level(Vec2::splat(20.));
    let rules = Rules { floor, limits: &Limits::default(), seed: wood.seed, zone: None, clearings: &[] };
    let before = places(&wood, &rules);
    assert!(wood.to_save().get("natural").is_none());
    assert!(!before.is_empty());
    for natural in [Some(false), Some(true)] {
        wood.natural = natural;
        assert!(wood.is_solid());
        assert_eq!(places(&wood, &rules), before);
    }
}

#[test]
fn the_widest_spacing_looks_only_at_the_squares_that_are_there() {
    let spot = Spot { height: 0., normal: Vec3::UP, paint: [0.; 4] };
    let good = [[0, 5], [1, 0], [1, 4], [1, 5], [1, 6], [1, i32::MAX - 1], [2, 9], [1 << 30, 5]].map(|at| (at, spot));
    let seen = |at, reach| near(&good, at, reach).map(|(at, _)| *at).collect::<Vec<_>>();
    assert_eq!(seen([1, 5], i32::MAX), good.map(|(at, _)| at));
    assert_eq!(seen([1, 5], 1), [[0, 5], [1, 4], [1, 5], [1, 6]]);
    assert_eq!(seen([1, 5], 0), [[1, 5]]);
    let limits = Limits::default();
    let floor = Floor::Level(Vec2::splat(20.));
    let rules = Rules { floor, limits: &limits, seed: 0, zone: None, clearings: &[] };
    let made = |spacing| places(&Scatter { density: 100., spacing, ..Scatter::default() }, &rules);
    assert!(made(2.).len() > 10);
    // Only one has room, and more than all of the ground is no more than that.
    assert_eq!(made(60.).len(), 1);
    assert_eq!(made(60.), made(1e30));
}

#[test]
fn a_long_and_narrow_area_has_no_more_squares_than_anybody_can_look_at() {
    let scatter = Scatter::default();
    let size = Vec2::new(1e30, 1e-3);
    let many = Squares::wanted(&scatter, size, None).unwrap();
    assert!(many.count() > MOST_SQUARES);
    let fewer = many.bounded(size, None);
    assert!((1..=MOST_SQUARES).contains(&fewer.count()));
    // An ordinary one keeps its grid.
    let size = Vec2::new(300., 200.);
    let own = Squares::wanted(&scatter, size, None).unwrap();
    let (side, count) = (own.side, own.count());
    let same = own.bounded(size, None);
    assert_eq!((same.side, same.count()), (side, count));
}

#[test]
fn an_area_below_nothing_has_no_squares_for_a_zone() {
    let limits = Limits::default();
    let to = [[1., 0.], [0., 1.], [0., 0.]];
    let zone = Some(Zone { to, middle: [0.; 2], reach: 5., radius: 5., half: None, soft: 1. });
    let scatter = Scatter { density: 100., ..Scatter::default() };
    for size in [Vec2::new(-20., 20.), Vec2::new(-20., -20.), Vec2::new(f32::NAN, 20.)] {
        let floor = Floor::Level(size);
        assert!(places(&scatter, &Rules { floor, limits: &limits, seed: 0, zone, clearings: &[] }).is_empty());
    }
}

#[test]
fn an_area_that_nothing_can_fill_is_empty_and_told() {
    let mut types = Types::new();
    crate::types(&mut types);
    let mut world = World::with_types(types);
    let wood = world.spawn("wood");
    let meadow = world.spawn("meadow");
    let mut store = Store::default();
    for (area, said) in [
        (Vec2::new(-100., 100.), "area = [100, 100]"),
        (Vec2::new(-3., -4.), "area = [3, 4]"),
        (Vec2::new(f32::NAN, 5.), "area = [0, 5]"),
        (Vec2::new(f32::INFINITY, 5.), "finite"),
    ] {
        world.insert(wood, Scatter { area: Some(area), density: 100., ..Scatter::default() });
        world.insert(meadow, Grass { area: Some(area), ..Grass::default() });
        let grounds = store.grounds(&world, &Files);
        assert!(store.things(&world, wood, &grounds, &Files).unwrap().what.is_empty());
        let faults = store.problems(&world, &Files);
        assert_eq!(faults.len(), 2, "{faults:?}");
        for (fault, name) in faults.iter().zip(["`wood`", "`meadow`"]) {
            assert!(fault.cause.contains(name) && fault.fix.contains(said), "{fault:?}");
        }
    }
}
