//! Neighbours prepared independently must not need to find each other in memory.
use agentengine_core::{Vec2, Vec3, jobs::Pending};
use agentengine_land::*;
use agentengine_reflect::{Reflect, parse};
use agentengine_world::{Entity, Transform, Types, World};
use std::sync::Arc;

struct Files;
impl Around for Files {
    fn picture(&self, _: &str) -> Option<(Arc<Picture>, u64)> {
        None
    }
    fn top(&self, _: &World, _: Entity) -> Option<(Vec2, f32)> {
        None
    }
}

fn world() -> World {
    let mut types = Types::new();
    agentengine_land::types(&mut types);
    World::with_types(types)
}

fn tile(w: &mut World, x: i32, z: i32, origin: Vec2, terrain: Terrain) -> Entity {
    let center = |i: i32, origin: f32, size: f32| (f64::from(origin) + (f64::from(i) + 0.5) * f64::from(size)) as f32;
    let at = Vec3::new(center(x, origin.x, terrain.size.x), -4., center(z, origin.y, terrain.size.y));
    let e = w.spawn(&format!("tile-{x}-{z}"));
    w.with(e, Transform::at(at)).with(e, terrain).with(e, TerrainTile { origin });
    e
}

fn stamp(w: &mut World, name: &str, transform: Transform, stamp: Stamp) -> Entity {
    let e = w.spawn(name);
    w.with(e, transform).with(e, stamp);
    e
}

fn field(w: &World, e: Entity) -> Arc<Field> {
    let made = Store::default().prepare_for(w, &Files, &[e]).unwrap();
    assert_eq!(made.grounds.0.len(), 1);
    made.grounds.of(e).unwrap().field.clone()
}

fn bits(v: Vec3) -> [u32; 3] {
    v.to_array().map(f32::to_bits)
}

/// Every vertex, both ends included, and hits between vertices. Also check
/// the derivative against the two actual interior columns, not just equality.
fn seam(a: &Field, b: &Field, east: bool) {
    let (n, count, width) = if east { (a.columns, a.rows, a.size.x) } else { (a.rows, a.columns, a.size.y) };
    let axes = |i, j| if east { [i, j] } else { [j, i] };
    let index = |i, j| {
        let [x, z] = axes(i, j);
        (z * (a.columns + 1) + x) as usize
    };
    let [dx, dz] = a.cell();
    let (step, along) = if east { (dx, dz) } else { (dz, dx) };
    let half = f64::from(width) * 0.5;
    for j in 0..=count {
        let ([x, z], [u, v]) = (axes(n, j), axes(0, j));
        assert_eq!(a.heights[index(n, j)].to_bits(), b.heights[index(0, j)].to_bits());
        assert_eq!(a.paint[index(n, j)], b.paint[index(0, j)]);
        assert_eq!(a.pattern(x, z).to_array().map(f32::to_bits), b.pattern(u, v).to_array().map(f32::to_bits));
        let normal = a.corner_normal(x, z);
        assert_eq!(bits(normal), bits(b.corner_normal(u, v)));
        let rise = (f64::from(a.heights[index(n - 1, j)]) - f64::from(b.heights[index(1, j)])) / (2. * step);
        let derivative = if east { normal.x } else { normal.z };
        assert!((f64::from(derivative / normal.y) - rise).abs() < 1e-5);
        let spot = |f: &Field, side: f64| {
            let t = if j == count { 0. } else { 0.375 };
            let here = (f64::from(j) + t - 0.5 * f64::from(count)) * along;
            let (x, z) = if east { (side, here) } else { (here, side) };
            let exact = f.spot(x, z).unwrap();
            let smooth = f.surface(x, z).unwrap();
            (f.height(x, z).unwrap().to_bits(), bits(exact.normal), bits(smooth.normal), smooth.paint.map(f32::to_bits))
        };
        assert_eq!(spot(a, half), spot(b, -half));
    }
}

#[test]
fn independent_signed_tiles_share_edges_and_normals_across_four_kilometres() {
    // 16 x 250 m with the usual 32-cell rounding. Only these fields are built.
    let land = Terrain { size: Vec2::splat(250.), seed: 371, ..Terrain::default() };
    let single = |x, z| {
        let mut w = world();
        let e = tile(&mut w, x, z, Vec2::ZERO, land.clone());
        field(&w, e)
    };
    let nw = single(-8, -8);
    assert_eq!((nw.columns, nw.rows), (256, 256));
    assert_eq!(nw.pattern(0, 0), Vec2::splat(-2000.));
    assert_eq!(nw.tile_center(), Some(Vec2::splat(-1875.)));
    assert_eq!(single(7, 7).pattern(256, 256), Vec2::splat(2000.));
    assert!(nw.high - nw.low > 1.);
    seam(&nw, &single(-7, -8), true);
    seam(&nw, &single(-8, -7), false);
    seam(&single(-1, 0), &single(0, 0), true);
}

#[test]
fn all_landforms_use_the_same_lattice_at_a_distant_offset_origin() {
    let origin = Vec2::new(14.25, -7.5);
    for kind in [
        Landform::Flat,
        Landform::Hills,
        Landform::Mountains,
        Landform::Canyon,
        Landform::Islands,
        Landform::Dunes,
        Landform::Plateaus,
    ] {
        let land = Terrain { size: Vec2::new(69., 27.), cell: 1., kind, seed: 19, flat: 3., ..Terrain::default() };
        let mut w = world();
        let a = tile(&mut w, -114, 288, origin, land.clone());
        let b = tile(&mut w, -113, 288, origin, land.clone());
        let c = tile(&mut w, -114, 289, origin, land);
        let a = field(&w, a);
        seam(&a, &field(&w, b), true);
        seam(&a, &field(&w, c), false);
    }
}

fn level() -> Terrain {
    Terrain { size: Vec2::splat(32.), kind: Landform::Flat, rough: 0., height: 12., ..Terrain::default() }
}

#[test]
fn an_automatic_pad_reads_an_earlier_hill_beyond_the_seam_and_paint_has_one_order() {
    let make = |reverse: bool| {
        let mut w = world();
        // The hill does not touch x = 0, but the mean of the pad must include it.
        let hill = Stamp::Raise { at: Vec2::new(13., 0.), radius: 2., height: 10. };
        let left = Terrain { stamps: vec![hill], ..level() };
        let (a, b) = if reverse {
            let b = tile(&mut w, 0, 0, Vec2::ZERO, level());
            (tile(&mut w, -1, 0, Vec2::ZERO, left), b)
        } else {
            (tile(&mut w, -1, 0, Vec2::ZERO, left), tile(&mut w, 0, 0, Vec2::ZERO, level()))
        };
        let center = Transform::at(Vec3::new(0., 0., 16.));
        let pad = Stamp::Flatten { at: Vec2::ZERO, radius: 0., size: Some(Vec2::new(10., 4.)), height: None, soft: 2. };
        stamp(&mut w, "pad", center, pad);
        let paint = |paint| Stamp::Paint { at: Vec2::ZERO, radius: 2., soft: 1., paint };
        let mut layers = [("first", Paint::Shore), ("last", Paint::Path)];
        if reverse {
            layers.reverse();
        }
        for (name, layer) in layers {
            stamp(&mut w, name, center, paint(layer));
        }
        (field(&w, a), field(&w, b))
    };
    let (left, right) = make(false);
    let (again, other) = make(true);
    seam(&left, &other, true);
    assert_eq!((left.clone(), right), (again, other));
    let hit = left.surface(16., 0.).unwrap();
    assert!(hit.height > 0.5 && hit.height < 1.);
    assert_eq!(hit.paint, [1., 0., 0., 0.]);
}

#[test]
fn lakes_roads_and_rotated_stamps_cross_an_edge_in_world_metres() {
    let mut w = world();
    let origin = Vec2::new(7200., -7500.);
    let terrain = Terrain { seed: 82, size: Vec2::splat(64.), ..Terrain::default() };
    let a = tile(&mut w, -1, 0, origin, terrain.clone());
    let b = tile(&mut w, 0, 0, origin, terrain);
    let at = |x, z| Transform::at(Vec3::new(origin.x + x, 3., origin.y + z));
    let pit = Stamp::Dig { at: Vec2::ZERO, radius: 4., depth: 3., soft: 2., level: None };
    stamp(&mut w, "bank", at(1., 9.), pit);
    let path = Stamp::Path {
        points: vec![Vec2::new(-720., 0.), Vec2::new(-670., 0.)],
        width: 3.,
        soft: 2.,
        depth: 0.5,
        paint: Paint::Path,
    };
    // The entity's centre is hundreds of metres away. Its curve is here.
    stamp(&mut w, "lane", at(700., 25.), path);
    let road = Road {
        points: vec![Vec2::new(-16., 0.), Vec2::new(0., 1.), Vec2::new(25., 0.)],
        widths: vec![2., 4., 6.],
        depth: 1.,
        paint: Paint::Peak,
        ..Road::default()
    };
    stamp(&mut w, "road", at(-2., 41.).turned(Vec3::UP, 11.), Stamp::Road(road));
    let pad = Stamp::Flatten { at: Vec2::ZERO, radius: 0., size: Some(Vec2::new(8., 4.)), height: Some(1.), soft: 1. };
    stamp(&mut w, "square", at(0., 56.).turned(Vec3::UP, 35.), pad);
    let left = field(&w, a);
    seam(&left, &field(&w, b), true);
    let at = |z: f64| left.surface(32., z - 32.).unwrap();
    assert_eq!(at(9.).paint[1], 1.);
    assert_eq!(at(25.).paint[0], 1.);
    assert_eq!(at(42.).paint[3], 1.);
    assert_eq!(at(56.).height, 8.);
}

#[test]
fn a_worker_builds_only_its_cell_and_the_live_world_reuses_all_three_results() {
    let mut w = world();
    let neighbor = tile(
        &mut w,
        -1,
        0,
        Vec2::ZERO,
        Terrain { stamps: vec![Stamp::Raise { at: Vec2::new(15., 0.), radius: 4., height: 2. }], ..level() },
    );
    w.with(neighbor, Scatter::default()).with(neighbor, Grass::default());
    let e = tile(&mut w, 0, 0, Vec2::ZERO, level());
    let trees = w.spawn("trees");
    w.attach(trees, Some(e)).unwrap();
    w.with(trees, Transform::default()).with(trees, Scatter { density: 5., ..Scatter::default() });
    w.with(e, Grass::default());
    let mut store = Store::default();
    let snapshot = w.clone();
    let mut worker = store.clone();
    let job = Pending::apart(move || worker.prepare_for(&snapshot, &Files, &[trees, e, trees]));
    // A separate cell, absent from the snapshot, must not invalidate this one.
    let far = tile(&mut w, 100, 0, Vec2::ZERO, level());
    w.with(far, Clearing::default()).with(far, Stamp::Raise { at: Vec2::ZERO, radius: 8., height: 5. });
    let prepared = job.collect().unwrap().unwrap();
    assert_eq!(prepared.grounds.0.len(), 1);
    assert_eq!((prepared.things.len(), prepared.covers.len()), (1, 1));
    assert_eq!((prepared.things[0].0, prepared.covers[0].0), (trees, e));
    let g = prepared.grounds.of(e).unwrap();
    assert!(g.field.height(-16., 0.).unwrap() > 1.);
    let grounds = store.grounds(&w, &Files);
    assert!(Arc::ptr_eq(&g.field, &grounds.of(e).unwrap().field));
    assert!(!Arc::ptr_eq(&g.field, &grounds.of(far).unwrap().field));
    let things = store.things(&w, trees, &grounds, &Files).unwrap();
    let grass = store.cover(&w, e, &grounds, &Files).unwrap();
    assert!(!things.what.is_empty() && !grass.what.bytes.is_empty());
    assert!(Arc::ptr_eq(&prepared.things[0].1.what, &things.what));
    assert!(Arc::ptr_eq(&prepared.covers[0].1.what, &grass.what));

    w.get_mut::<Grass>(e).unwrap().height = 2.;
    w.get_mut::<Scatter>(trees).unwrap().natural = Some(true);
    w.get_mut::<Terrain>(e).unwrap().solid = false;
    let again = store.prepare_for(&w, &Files, &[e, trees]).unwrap();
    assert!(!again.grounds.of(e).unwrap().solid);
    assert!(Arc::ptr_eq(&again.grounds.of(e).unwrap().field, &g.field));
    assert!(Arc::ptr_eq(&again.things[0].1.what, &things.what));
    assert!(Arc::ptr_eq(&again.covers[0].1.what, &grass.what));

    // A clearing that reaches this terrain changes only growth.
    w.with(e, Clearing { radius: 6., ..Clearing::default() });
    let changed = store.prepare_for(&w, &Files, &[e, trees]).unwrap();
    assert!(Arc::ptr_eq(&changed.grounds.of(e).unwrap().field, &g.field));
    assert_ne!(changed.covers[0].1.what.bytes, grass.what.bytes);
    assert_ne!(changed.things[0].1.what, things.what);
    // A neighbour's stamp changes the field as well.
    w.get_mut::<Terrain>(neighbor).unwrap().stamps.clear();
    let edited = store.prepare(&w, &Files).unwrap();
    assert_ne!(edited.grounds.of(e).unwrap().hash, g.hash);
    assert_eq!(edited.grounds.of(e).unwrap().field.height(-16., 0.), Some(0.));
    let edited_grass = edited.covers.iter().find(|(entity, _)| *entity == e).unwrap();
    let edited_trees = edited.things.iter().find(|(entity, _)| *entity == trees).unwrap();
    assert!(!Arc::ptr_eq(&edited_grass.1.what, &changed.covers[0].1.what));
    assert!(!Arc::ptr_eq(&edited_trees.1.what, &changed.things[0].1.what));
}

#[test]
fn the_cache_follows_road_heights_outside_the_tile_and_retains_the_old_result_for_undo() {
    let mut w = world();
    let tile = tile(&mut w, 0, 0, Vec2::ZERO, level());
    let hill = Stamp::Raise { at: Vec2::ZERO, radius: 1.5, height: 7. };
    let source = stamp(&mut w, "hill", Transform::at(Vec3::new(-5., 0., 16.)), hill);
    let path = Stamp::Path {
        points: vec![Vec2::new(-9., 16.), Vec2::new(15., 16.)],
        width: 3.,
        soft: 1.,
        depth: 0.,
        paint: Paint::Path,
    };
    stamp(&mut w, "road", Transform::default(), path);
    let mut store = Store::default();
    let mut make = |w: &World| store.grounds(w, &Files).of(tile).unwrap().field.clone();
    let raised = make(&w);
    assert!(raised.height(-16., 0.).unwrap() > 0.);
    w.get_mut::<Transform>(source).unwrap().position.x = -80.;
    let level = make(&w);
    assert_eq!(level.height(-16., 0.), Some(0.));
    w.get_mut::<Transform>(source).unwrap().position.x = -5.;
    assert!(Arc::ptr_eq(&raised, &make(&w)));
}

#[test]
fn growth_evicts_old_inputs_even_without_another_grounds_call() {
    let mut w = world();
    let e = tile(&mut w, 0, 0, Vec2::ZERO, Terrain { size: Vec2::splat(4.), ..level() });
    w.with(e, Grass::default()).with(e, Scatter::default());
    let mut store = Store::default();
    let grounds = store.grounds(&w, &Files);
    let first = store.cover(&w, e, &grounds, &Files).unwrap().what;
    let bytes = first.bytes.clone();
    let old_grass = Arc::downgrade(&first);
    let old_things = Arc::downgrade(&store.things(&w, e, &grounds, &Files).unwrap().what);
    for seed in 1..=150 {
        w.get_mut::<Grass>(e).unwrap().seed = seed;
        w.get_mut::<Scatter>(e).unwrap().seed = seed;
        store.cover(&w, e, &grounds, &Files).unwrap();
        store.things(&w, e, &grounds, &Files).unwrap();
    }
    assert_eq!(bytes, first.bytes);
    drop(first);
    assert!(old_grass.upgrade().is_none() && old_things.upgrade().is_none());
    w.get_mut::<Grass>(e).unwrap().seed = 0;
    assert_eq!(store.cover(&w, e, &grounds, &Files).unwrap().what.bytes, bytes);
}

#[test]
fn tiled_input_is_opt_in_and_invalid_worlds_have_named_fixes() {
    let spec = TerrainTile { origin: Vec2::new(1., 2.) };
    assert_eq!(parse::<TerrainTile>(&spec.to_save()).unwrap(), spec);
    let mut w = world();
    let e = tile(&mut w, -1, 0, Vec2::ZERO, level());
    let mut store = Store::default();
    let check = |w: &World| {
        let fault = Store::default().prepare(w, &Files).unwrap_err();
        assert!(fault.cause.contains("tile--1-0") && !fault.fix.is_empty(), "{fault:?}");
        assert!(Store::default().problems(w, &Files).contains(&fault));
    };
    w.remove::<TerrainTile>(e);
    let ordinary = field(&w, e);
    assert_eq!(ordinary.tile_center(), None);
    let hash = store.grounds(&w, &Files).of(e).unwrap().hash;
    w.with(e, TerrainTile::default());
    assert_ne!(store.grounds(&w, &Files).of(e).unwrap().hash, hash);
    let place = *w.get::<Transform>(e).unwrap();
    for bad in [Transform::default(), place.turned(Vec3::UP, 90.), place.scaled(Vec3::splat(2.))] {
        w.insert(e, bad);
        check(&w);
    }
    w.insert(e, place);
    for bad in [
        Terrain { cell: 0., ..level() },
        Terrain { size: Vec2::splat(4096.), ..level() },
        Terrain { width: f32::NAN, ..level() },
        Terrain { rim: 1., ..level() },
        Terrain { picture: Some("missing".to_owned()), ..level() },
        Terrain {
            stamps: vec![Stamp::Dig { at: Vec2::ZERO, radius: 2e9, soft: 1., depth: 2., level: None }],
            ..level()
        },
        Terrain { stamps: vec![Stamp::Raise { at: Vec2::ZERO, radius: -1., height: 1. }], ..level() },
    ] {
        w.insert(e, bad);
        check(&w);
    }
    w.remove::<Terrain>(e);
    check(&w);
}

#[test]
fn one_world_picture_uses_a_pixel_per_corner_and_its_shape_is_part_of_the_key() {
    struct Image(usize);
    impl Around for Image {
        fn picture(&self, _: &str) -> Option<(Arc<Picture>, u64)> {
            let values = (0..65 * 66).map(|i| (i % 65) as f32 / 64.).collect();
            Some((Arc::new(Picture { columns: self.0, values }), 1))
        }
        fn top(&self, _: &World, _: Entity) -> Option<(Vec2, f32)> {
            None
        }
    }
    let land = Terrain { picture: Some("slope".into()), height: 64., ..level() };
    let mut w = world();
    let a = tile(&mut w, 0, 0, Vec2::ZERO, land.clone());
    let b = tile(&mut w, 1, 0, Vec2::ZERO, land);
    let mut store = Store::default();
    let grounds = store.prepare(&w, &Image(65)).unwrap().grounds;
    let (left, right) = (grounds.of(a).unwrap(), grounds.of(b).unwrap());
    seam(&left.field, &right.field, true);
    assert_eq!(left.field.height(16., 0.), Some(32.));
    assert_eq!(right.field.height(16., 0.), Some(64.));
    let other = store.prepare(&w, &Image(66)).unwrap();
    assert_ne!(other.grounds.of(a).unwrap().hash, left.hash);
    assert!(store.prepare(&w, &Image(0)).unwrap_err().fix.contains("rectangular"));
    assert!(store.prepare(&w, &Image(10000)).is_err());
}

#[test]
fn hard_pads_cross_the_seam_even_when_anonymous_stamps_have_different_slots() {
    let make = |reverse: bool| {
        let mut w = world();
        let index = if reverse { -1 } else { 0 };
        let e = tile(&mut w, index, 0, Vec2::ZERO, level());
        let mut heights = [2., 6.];
        if reverse {
            heights.reverse();
        }
        for height in heights {
            let pad = Stamp::Flatten { at: Vec2::ZERO, radius: 3., size: None, height: Some(height), soft: 0. };
            stamp(&mut w, "", Transform::at(Vec3::new(0., -4., 16.)), pad);
        }
        field(&w, e)
    };
    let (a, b) = (make(true), make(false));
    seam(&a, &b, true);
    let h = a.height(16., 0.).unwrap();
    assert!(h == 2. || h == 6.);
    assert_eq!(b.height(-14., 0.), Some(h));
    assert_eq!(b.height(-12., 0.), Some(0.));
}

#[test]
fn the_guide_reads_as_components_and_a_bad_path_names_its_owner() {
    use agentengine_world::Component;
    assert_eq!(TerrainTile::NAME, "terrain_tile");
    let guide = include_str!("../../Tiles.md").split("```toml").nth(1).unwrap().split("```").next().unwrap();
    let scene: agentengine_reflect::Value = agentengine_core::table::parse("tiles.toml", guide).unwrap();
    let mut w = world();
    let mut add = |name: &str| {
        let spec = &scene["entities"][name];
        let entity = w.spawn(name);
        w.with(entity, Transform::at(parse(&spec["at"]).unwrap()));
        if name == "mound" {
            w.with(entity, parse::<Stamp>(&spec["stamp"]).unwrap());
        } else {
            w.with(entity, parse::<Terrain>(&spec["terrain"]).unwrap());
            w.with(entity, parse::<TerrainTile>(&spec["terrain_tile"]).unwrap());
        }
        entity
    };
    let (west, east, owner) = (add("west"), add("east"), add("mound"));
    let mut store = Store::default();
    let made = store.prepare(&w, &Files).unwrap();
    seam(&made.grounds.of(west).unwrap().field, &made.grounds.of(east).unwrap().field, true);
    let road = Stamp::Road(Road { points: vec![Vec2::ZERO; 2], widths: vec![2.; 2], ..Road::default() });
    w.insert(owner, road);
    let fault = store.prepare(&w, &Files).unwrap_err();
    assert!(fault.cause.contains("mound") && fault.fix.contains("duplicate"), "{fault:?}");
    w.rename(owner, "bend");
    assert!(store.prepare(&w, &Files).unwrap_err().cause.contains("bend"));
}

#[test]
fn file_stamps_only_stand_in_for_reserved_owners() {
    let mut live = world();
    let pad = Stamp::Raise { at: Vec2::new(15., 0.), radius: 5., height: 2. };
    let west = tile(&mut live, -1, 0, Vec2::ZERO, Terrain { stamps: vec![pad], ..level() });
    let east = tile(&mut live, 0, 0, Vec2::ZERO, level());
    let center = Transform::at(Vec3::new(-1., 0., 16.));
    let bump = stamp(&mut live, "bump", center, Stamp::Raise { at: Vec2::ZERO, radius: 7., height: 3. });
    let all = field(&live, east);
    let mut files = live.clone();
    files.suspend(east);
    live.set_margin(Some(Arc::new(files)));
    live.suspend(west);
    live.suspend(bump);
    let alone = field(&live, east);
    assert_eq!(alone.heights, all.heights);
    assert_eq!(alone.corner_normal(0, 16), all.corner_normal(0, 16));

    // A render or worker copy inherits the same margin. A live edit wins,
    // and freeing a handle doesn't make its old stamp reappear.
    let mut copy = live.clone();
    assert!(copy.resume(bump));
    copy.with(bump, center).with(bump, Stamp::Raise { at: Vec2::ZERO, radius: 7., height: 6. });
    assert_ne!(field(&copy, east).heights, all.heights);
    assert!(copy.despawn(bump));
    assert_ne!(field(&copy, east).heights, all.heights);
    assert_eq!(field(&live, east).heights, all.heights);
}
