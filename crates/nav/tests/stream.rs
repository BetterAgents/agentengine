//! Independently built cells, their seams, paths and saves.
use agentengine_core::{Aabb, Transform3D, Vec2, Vec3, jobs::Pending};
use agentengine_nav::{Costs, Link, NavMap, NavMesh, NavSettings, NoPath, Piece, PreparedTiles, Walker, navigate};
use agentengine_reflect::{Reader, copy_with, load, load_with, save, state_hash};
use agentengine_world::{Transform, World};
use std::collections::BTreeMap;
use std::sync::Arc;

#[test]
fn ground_without_a_map_keeps_its_hash_and_height_bits() {
    let heights = (0..41 * 41).map(|i| (i % 41 + i / 41) as f32 * 0.125 - 5.).collect();
    let floor = Piece::heights(Transform3D::IDENTITY, Vec2::splat(40.), 41, heights);
    let mut mesh = NavMesh::build(NavSettings::default(), [("bank", floor)]).unwrap();
    let a = Vec3::new(-12.45, -2., -6.);
    let b = Vec3::new(15., 2., 2.);
    mesh.put_link("jump", Link::new(a, b).cost(3.)).unwrap();
    let mut world = World::new();
    let walker = world.spawn("walker");
    world.with(walker, Transform::at(a)).with(walker, Walker::default().with_goal(b));
    for _ in 0..20 {
        navigate(&mut world, &mesh, 1. / 60.);
    }
    assert_eq!(state_hash(&mesh), 0xf0d8_bf24_e271_4b9b);
    assert_eq!(state_hash(&world), 0x376a_42a6_9a5e_4b32);
    assert_eq!(state_hash(&mesh.path(a, b).unwrap()), 0xbd18_5871_d7be_911f);
    let mut hash = agentengine_reflect::StateHash::new();
    for i in -79..80 {
        let x = i as f32 * 0.20983;
        hash.float32(mesh.nearest(Vec3::new(x, x * 0.125, -1.)).unwrap().y);
    }
    assert_eq!(hash.finish(), 0x7753_599c_6e0f_a0e2);
}

fn settings() -> NavSettings {
    NavSettings { cell: Some(0.25), ..NavSettings::default() }
}

fn v(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0., z)
}

fn floor(x: f32, z: f32, width: f32, depth: f32) -> Piece {
    Piece::block(Aabb::new(Vec3::new(x, -1., z), Vec3::new(width, 1., depth)))
}

fn pieces() -> [(&'static str, Piece); 3] {
    let wall = |x, z| Piece::block(Aabb::new(v(x, z), Vec3::new(1., 4., 17.)));
    [("floor", floor(-32., 0., 96., 32.)), ("wall", wall(-0.5, 0.)), ("other", wall(31.5, 15.))]
}

fn cell(map: &NavMap, x: i32) -> PreparedTiles {
    map.prepare([x, 0], pieces(), BTreeMap::new()).unwrap()
}

#[test]
fn independent_workers_join_like_a_single_build_in_either_order() {
    let map = NavMap::new(settings(), 32., [[-1, 0], [0, 0], [1, 0]]).unwrap();
    let (low, high) = map.bounds([-1, 0]).unwrap();
    assert!(low.x < -32. && low.y < 0. && high.x > 0. && high.y > 32.);
    let jobs = [-1, 0, 1].map(|x| {
        let map = map.clone();
        Pending::spawn(move || cell(&map, x))
    });
    let mut mesh = map.mesh();
    let mut reverse = map.mesh();
    let made = jobs.into_iter().rev().map(|j| j.collect().unwrap()).collect::<Vec<_>>();
    assert_eq!(mesh.tile_count(), 0);
    for batch in &made {
        reverse.install(batch).unwrap();
    }
    for batch in made.iter().rev() {
        mesh.install(batch).unwrap();
    }
    let together = NavMesh::build(settings(), pieces()).unwrap();
    assert_eq!(mesh.tile_count(), 12);
    assert_eq!(mesh.version(), 3);
    assert_eq!(state_hash(&mesh), state_hash(&reverse));
    assert_eq!(save(&mesh), save(&reverse));
    assert_eq!(mesh.shapes(), together.shapes());
    assert_eq!(mesh.edges(), together.edges());
    let (a, b) = (v(-25., 2.), v(55., 29.));
    assert_eq!(mesh.path(a, b).unwrap(), together.path(a, b).unwrap());
    assert_eq!(mesh.path(b, a).unwrap(), reverse.path(b, a).unwrap());
    assert!(mesh.uninstall([0, 0]) && !mesh.uninstall([0, 0]));
    assert_eq!(mesh.version(), 4);
    assert_eq!(mesh.tile_count(), 8);
    assert_eq!(mesh.nearest(v(8., 8.)), None);
    assert_eq!(mesh.path(a, b), Err(NoPath::Islands));
    assert!(mesh.ray(v(-3., 24.), v(5., 24.)).is_some());
    assert_eq!(reverse.path(a, b), together.path(a, b));
    mesh.install(&made[1]).unwrap();
    assert_eq!(mesh.path(a, b), together.path(a, b));
    mesh.install(&made[1]).unwrap();
    assert_eq!(mesh.version(), 5);
}

#[test]
fn partial_arrivals_save_only_inputs_and_changes_to_owned_links() {
    let map = Arc::new(NavMap::new(settings(), 32., [[0, 0], [1, 0]]).unwrap());
    let (a, b) = (v(2., 4.), v(54., 4.));
    let links = [("one".to_owned(), Link::new(a, b).cost(1.)), ("two".to_owned(), Link::new(a, b))];
    let first = map.prepare([0, 0], pieces(), links.into()).unwrap();
    let other = cell(&map, 1);
    let mut mesh = map.mesh();
    mesh.install_prefix(&first, 1).unwrap();
    assert_eq!(mesh.installed([0, 0]), 1);
    assert_eq!(mesh.nearest(v(21., 7.)), None);
    assert!(mesh.problems().is_empty());
    assert_eq!(mesh.path(a, b), Err(NoPath::NoGoal));
    assert!(mesh.open_link("one", false) && mesh.remove_link("two"));
    let bytes = save(&mesh);
    let raw = String::from_utf8(bytes.clone()).unwrap();
    assert!(!raw.contains("triangles") && !raw.contains("floor") && !raw.contains("portals"));
    let error = load::<NavMesh>(&bytes).unwrap_err();
    assert!(error.cause.contains("map cell") && !error.fix.is_empty());
    let reader = || Reader::tolerant().give(map.clone());
    let (mut restored, notes): (NavMesh, _) = load_with(&bytes, reader()).unwrap();
    let (mut cloned, _) = copy_with(&mesh, Reader::tolerant()).unwrap();
    assert!(notes.is_empty());
    for copy in [&restored, &cloned] {
        assert_eq!(state_hash(copy), state_hash(&mesh));
        assert_eq!(save(copy), bytes);
        assert_eq!(copy, &mesh);
    }
    for copy in [&mut mesh, &mut restored, &mut cloned] {
        copy.install(&first).unwrap();
        assert!(!copy.links()["one"].open && !copy.links().contains_key("two"));
        copy.install(&other).unwrap();
        assert!(copy.open_link("one", true));
        let path = copy.path(a, b).unwrap();
        assert_eq!(path.stops[0].link.as_deref(), Some("one"));
        assert!(copy.uninstall([1, 0]));
        assert!(copy.problems().is_empty());
        assert_eq!(copy.path(a, b), Err(NoPath::NoGoal));
        copy.install(&other).unwrap();
        let path = copy.path(a, b).unwrap();
        assert_eq!(path.stops[0].link.as_deref(), Some("one"));
        assert!(copy.uninstall([0, 0]));
        assert!(copy.links().is_empty());
    }
    assert_eq!(state_hash(&mesh), state_hash(&cloned));
    assert_eq!(save(&mesh), save(&restored));
}

#[test]
fn different_area_numbers_are_local_to_their_batch() {
    let map = NavMap::new(settings(), 32., [[0, 0], [1, 0]]).unwrap();
    let surface = floor(0., 0., 64., 32.);
    let batch = |n: i32, name| {
        let zone = Piece::zone(Aabb::new(v(n as f32 * 32. + 10., 0.), Vec3::new(5., 1., 32.)), name);
        map.prepare([n, 0], [("floor", surface.clone()), ("zone", zone)], BTreeMap::new()).unwrap()
    };
    let (first, second) = (batch(0, "z"), batch(1, "a"));
    let (a, b) = (v(2., 10.), v(30., 10.));
    let no = |name: &str| Costs::from([(name.to_owned(), f32::INFINITY)]);
    let mut mesh = map.mesh();
    mesh.install(&first).unwrap();
    let before = mesh.clone();
    mesh.install(&second).unwrap();
    assert_eq!(mesh.path_for(a, b, &no("z")), Err(NoPath::Forbidden));
    assert_eq!(mesh.path_for(a, b, &no("a")), before.path(a, b));
    assert_eq!(mesh.path_for(b, v(58., 10.), &no("a")), Err(NoPath::Forbidden));
    assert!(mesh.uninstall([1, 0]));
    assert_eq!(mesh.path_for(a, b, &no("z")), before.path_for(a, b, &no("z")));
}

#[test]
fn distant_cells_leave_no_dense_rectangle_or_strong_cache_behind() {
    let map = NavMap::new(settings(), 32., [[-240, -240], [240, 240]]).unwrap();
    let mut mesh = map.mesh();
    let mut keys = Vec::new();
    for i in [-240, 240] {
        let at = i as f32 * 32.;
        let batch = map.prepare([i, i], [("bank", floor(at, at, 32., 32.))], BTreeMap::new()).unwrap();
        mesh.install(&batch).unwrap();
        keys.push(batch.hash());
        assert!(mesh.nearest(v(at + 4., at + 4.)).is_some());
    }
    assert_eq!(mesh.tile_count(), 8);
    assert!(mesh.nearest(Vec3::ZERO).is_none());
    let copy = mesh.clone();
    assert!(mesh.uninstall([-240, -240]) && mesh.uninstall([240, 240]));
    assert_eq!((mesh.tile_count(), mesh.polygon_count()), (0, 0));
    assert!(keys.iter().all(|key| map.get(*key).is_some()));
    drop(copy);
    assert!(keys.iter().all(|key| map.get(*key).is_none()));
}

#[test]
fn installation_refuses_bad_inputs_before_changing_anything() {
    let layout = |size| NavMap::new(settings(), size, [[0, 0], [1, 0]]);
    assert!(layout(f32::NAN).is_err() && layout(1e7).is_err());
    assert!(NavMap::new(settings(), 32., [[i32::MAX, 0]]).is_err());
    let map = layout(32.).unwrap();
    let mut mesh = map.mesh();
    let named =
        |x| map.prepare([x, 0], pieces(), [("gate".to_owned(), Link::new(v(2., 4.), v(4., 4.)))].into()).unwrap();
    let first = named(0);
    mesh.install(&first).unwrap();
    let before = save(&mesh);
    assert!(mesh.install(&named(1)).unwrap_err().cause.contains("gate"));
    assert!(mesh.install(&cell(&layout(16.).unwrap(), 1)).is_err());
    assert!(mesh.install_prefix(&first, 5).is_err());
    assert!(mesh.install_prefix(&first, 0).is_err());
    assert!(mesh.put("wall", pieces()[1].1.clone()).is_err());
    assert!(map.prepare([2, 0], pieces(), BTreeMap::new()).is_err());
    let bad = Piece::triangles(&[Vec3::ZERO], &[0, 1, 2]);
    let fault = map.prepare([0, 0], [("bad", bad)], BTreeMap::new()).unwrap_err();
    assert!(fault.cause.contains("bad") && !fault.fix.is_empty());
    assert_eq!(save(&mesh), before);
}

#[test]
fn a_fresh_map_can_resolve_a_save_with_changed_costs_only_from_matching_inputs() {
    let cell = [0, 0];
    let map = NavMap::new(settings(), 32., [cell]).unwrap();
    let prepare = |map: &NavMap, height: f32| {
        let place = Transform3D { origin: v(16., 16.), ..Transform3D::IDENTITY };
        let land = Piece::heights(place, Vec2::splat(40.), 2, vec![height; 4]);
        let mud = Piece::zone(Aabb::new(v(13., 0.), Vec3::new(6., 2., 32.)), "mud");
        map.prepare(cell, [("mud", mud), ("land", land)], BTreeMap::new()).unwrap()
    };
    let first = prepare(&map, 0.);
    let mut mesh = map.mesh();
    mesh.install(&first).unwrap();
    mesh.set_area_cost("road", 0.5);
    mesh.set_area_cost("mud", f32::INFINITY);
    let (a, b) = (v(8., 4.), v(24., 4.));
    assert_eq!(mesh.path(a, b), Err(NoPath::Forbidden));
    let (hash, bytes) = (state_hash(&mesh), save(&mesh));
    let fresh = Arc::new(NavMap::new(mesh.settings().clone(), 32., [cell]).unwrap());
    let key = first.hash();
    drop((mesh, first, map));
    let wrong = prepare(&fresh, 1.);
    let reader = || Reader::tolerant().give(fresh.clone());
    assert_ne!(key, wrong.hash());
    let fault = load_with::<NavMesh>(&bytes, reader()).unwrap_err();
    assert!(fault.cause.contains(&format!("{key:016x}")) && !fault.fix.is_empty());
    let matching = prepare(&fresh, 0.);
    assert_eq!(key, matching.hash());
    let (mut mesh, notes) = load_with::<NavMesh>(&bytes, reader()).unwrap();
    assert!(notes.is_empty());
    assert_eq!(state_hash(&mesh), hash);
    assert_eq!(save(&mesh), bytes);
    assert_eq!(mesh.path(a, b), Err(NoPath::Forbidden));
    assert_eq!(mesh.nearest(a).unwrap().y, 0.);
    mesh.install(&wrong).unwrap();
    assert_eq!(mesh.nearest(a).unwrap().y, 1.);
}

#[test]
fn removed_links_still_have_an_owner_until_the_cell_is_replaced() {
    let map = NavMap::new(settings(), 32., [[0, 0], [1, 0]]).unwrap();
    let with_link =
        |x| map.prepare([x, 0], pieces(), [("door".to_owned(), Link::new(v(2., 4.), v(5., 4.)))].into()).unwrap();
    let mut mesh = map.mesh();
    let (a, b) = (with_link(0), with_link(1));
    mesh.install(&a).unwrap();
    assert!(mesh.remove_link("door"));
    let before = save(&mesh);
    assert!(mesh.install(&b).unwrap_err().cause.contains("door"));
    assert_eq!(save(&mesh), before);
    mesh.install(&cell(&map, 0)).unwrap();
    mesh.install(&b).unwrap();
    assert!(mesh.links().contains_key("door"));
}
