//! A missing map cell is a reason to wait. A missing way on the ground is still a failure.
use agentengine_core::{Aabb, Vec3};
use agentengine_nav::{
    Happened, Link, NavMap, NavMesh, NavSettings, NoPath, Options, Piece, PreparedTiles, Stuck, Walker, WalkerState,
    explain, navigate, navigate_with, types,
};
use agentengine_reflect::{Reader, load_with, save, state_hash};
use agentengine_world::{Entity, Transform, Types, World};
use std::collections::BTreeMap;
use std::sync::Arc;

const STEP: f64 = 1. / 30.;
const WAIT: WalkerState = WalkerState::Approaching(NoPath::Unloaded);

fn v(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0., z)
}

fn map(width: f32, cells: impl IntoIterator<Item = [i32; 2]>) -> NavMap {
    NavMap::new(NavSettings { cell: Some(0.25), ..NavSettings::default() }, width, cells).unwrap()
}

fn floor() -> Piece {
    Piece::block(Aabb::new(Vec3::new(-64., -1., -64.), Vec3::new(160., 1., 160.)))
}

fn prepare(map: &NavMap, cell: [i32; 2]) -> PreparedTiles {
    map.prepare(cell, [("floor", floor())], BTreeMap::new()).unwrap()
}

fn world() -> World {
    let mut all = Types::new();
    types(all.add::<Transform>());
    World::with_types(all)
}

fn add(world: &mut World, name: &str, from: Vec3, to: Vec3) -> Entity {
    let id = world.spawn(name);
    world.with(id, Transform::at(from)).with(id, Walker::default().with_goal(to));
    id
}

fn at(world: &World, id: Entity) -> Vec3 {
    world.get::<Transform>(id).unwrap().position
}

fn walk_to_edge(world: &mut World, id: Entity, mesh: &NavMesh) -> Vec3 {
    // Long after the walker's ordinary patience and retry interval have run out.
    for _ in 0..450 {
        let events = navigate(world, mesh, STEP);
        let walker = world.get::<Walker>(id).unwrap();
        assert!(events.is_empty(), "{events:?} at {:?}", at(world, id));
        assert_eq!(walker.state, WAIT);
    }
    assert!(world.get::<Walker>(id).unwrap().path().next().is_none());
    assert!(explain(world, mesh).is_empty());
    at(world, id)
}

#[test]
fn a_way_around_a_hole_waits_at_each_edge_and_resumes_even_after_a_save() {
    let cells = [[0, 0], [0, 1], [1, 1], [2, 1], [2, 0]];
    let map = Arc::new(map(16., cells));
    let mut mesh = map.mesh();
    let (from, to) = (v(8., 4.), v(40., 4.));
    assert_eq!(mesh.coarse_path(from, to).unwrap(), cells);
    assert_eq!(mesh.coarse_path(from, v(24., 4.)), None);
    let mut world = world();
    let id = add(&mut world, "walker", from, to);
    // Even its start is still away.
    assert_eq!(walk_to_edge(&mut world, id, &mesh), from);
    mesh.install(&prepare(&map, cells[0])).unwrap();
    let first = walk_to_edge(&mut world, id, &mesh);
    assert!((first.x - 8.).abs() < 0.1 && first.z > 15.8 && first.z <= 16., "{first:?}");
    // Having ground at the goal alone does not make a way there.
    mesh.install(&prepare(&map, cells[4])).unwrap();
    assert_eq!(mesh.path(from, to), Err(NoPath::Islands));
    assert_eq!(walk_to_edge(&mut world, id, &mesh), first);
    mesh.install(&prepare(&map, cells[1])).unwrap();
    let second = walk_to_edge(&mut world, id, &mesh);
    assert!(second.x > 15.8 && (second.z - 24.).abs() < 0.1, "{second:?}");
    let mut all = Types::new();
    types(all.add::<Transform>());
    let (mut copy, notes): (World, _) = load_with(&save(&world), Reader::tolerant().give(Arc::new(all))).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let (mut again, notes): (NavMesh, _) = load_with(&save(&mesh), Reader::tolerant().give(map.clone())).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let mut arrived = 0;
    for tick in 0..700 {
        if tick == 0 || tick == 250 {
            let next = prepare(&map, cells[if tick == 0 { 2 } else { 3 }]);
            mesh.install(&next).unwrap();
            again.install(&next).unwrap();
        }
        let events = navigate(&mut world, &mesh, STEP);
        assert_eq!(events, navigate(&mut copy, &again, STEP));
        assert_eq!(state_hash(&world), state_hash(&copy));
        for event in events {
            assert_eq!(event.happened, Happened::Arrived);
            arrived += 1;
        }
        if tick < 250 {
            assert_eq!(world.get::<Walker>(id).unwrap().state, WAIT);
        }
    }
    assert_eq!(arrived, 1);
    assert!(at(&world, id).distance_to(to) < 0.2);
}

#[test]
fn a_partial_cell_is_enough_to_go_on_and_an_unload_discards_queued_paths() {
    let map = map(32., [[-1, 0], [0, 0]]);
    let mut mesh = map.mesh();
    let first = prepare(&map, [-1, 0]);
    let next = prepare(&map, [0, 0]);
    mesh.install(&first).unwrap();
    mesh.install_prefix(&next, 1).unwrap();
    let mut world = world();
    let (start, end) = (v(-4., 8.), v(29., 8.));
    let id = add(&mut world, "walker", start, end);
    let edge = walk_to_edge(&mut world, id, &mesh);
    assert!(edge.x > 15.8 && edge.x <= 16., "{edge:?}");
    mesh.install_prefix(&next, 2).unwrap();
    for _ in 0..200 {
        navigate(&mut world, &mesh, STEP);
    }
    assert!(world.get::<Walker>(id).unwrap().has_arrived());
    let mut people = World::new();
    let a = add(&mut people, "a", start, end);
    let b = add(&mut people, "b", v(-6., 12.), v(27., 12.));
    for _ in 0..15 {
        navigate(&mut people, &mesh, STEP);
    }
    let before = at(&people, b);
    assert_eq!(people.get::<Walker>(b).unwrap().state, WalkerState::Moving);
    assert!(mesh.uninstall([0, 0]));
    let one = Options { work: 1, ..Options::default() };
    navigate_with(&mut people, &mesh, STEP, &one);
    assert_eq!(people.get::<Walker>(a).unwrap().state, WAIT);
    let queued = people.get::<Walker>(b).unwrap();
    assert_eq!(queued.state, WalkerState::Planning);
    assert!(queued.path().next().is_none());
    assert_eq!(at(&people, b), before);
    navigate_with(&mut people, &mesh, STEP, &one);
    assert_eq!(people.get::<Walker>(b).unwrap().state, WAIT);
}

#[test]
fn an_unknown_goal_a_map_gap_and_a_loaded_wall_still_fail() {
    let mut world = world();
    let map = map(16., [[0, 0], [2, 0], [0, 1]]);
    let mut mesh = map.mesh();
    let from = v(3., 5.);
    let gap = v(40., 5.);
    assert!(mesh.coarse_path(from, gap).is_none());
    assert!(NavMesh::default().coarse_path(from, gap).is_none());
    let wall = Piece::block(Aabb::new(v(7., -4.), Vec3::new(2., 4., 24.)));
    mesh.install(&map.prepare([0, 0], [("floor", floor()), ("wall", wall)], BTreeMap::new()).unwrap()).unwrap();
    mesh.install(&prepare(&map, [2, 0])).unwrap();
    let far = add(&mut world, "far", from, gap);
    let outside = add(&mut world, "outside", v(3., 7.), v(24., 7.));
    let across = add(&mut world, "across", v(3., 9.), v(13., 9.));
    let events = navigate(&mut world, &mesh, STEP);
    assert_eq!(events.len(), 3);
    for (id, why) in [(far, NoPath::Islands), (outside, NoPath::NoGoal), (across, NoPath::Islands)] {
        assert_eq!(world.get::<Walker>(id).unwrap().state, WalkerState::Stuck(Stuck::NoPath(why)));
    }
}

#[test]
fn an_arriving_link_at_the_start_is_taken_and_no_link_is_taken_to_missing_ground() {
    let map = map(16., [[0, 0], [1, 0], [2, 0]]);
    let (a, b) = (v(2., 8.), v(20., 8.));
    let first = map
        .prepare([0, 0], [("ground", floor())], [("gate".to_owned(), Link::new(a, b).cost(0.).wait())].into())
        .unwrap();
    let other = prepare(&map, [1, 0]);
    let mut mesh = map.mesh();
    mesh.install(&first).unwrap();
    mesh.install(&other).unwrap();
    let mut world = world();
    let id = add(&mut world, "walker", a, b);
    assert_eq!(navigate(&mut world, &mesh, STEP)[0].happened, Happened::WaitsAtLink("gate".into()));
    assert!(mesh.uninstall([1, 0]));
    world.get_mut::<Walker>(id).unwrap().cross();
    assert!(navigate(&mut world, &mesh, STEP).is_empty());
    assert_eq!(world.get::<Walker>(id).unwrap().state, WAIT);
    mesh.install(&other).unwrap();
    assert_eq!(navigate(&mut world, &mesh, STEP)[0].happened, Happened::WaitsAtLink("gate".into()));
    // An unrelated arrival can invalidate the path but not the permission
    // to take the same link when it is still the next stop.
    mesh.install(&prepare(&map, [2, 0])).unwrap();
    world.get_mut::<Walker>(id).unwrap().cross();
    assert_eq!(navigate(&mut world, &mesh, STEP)[0].happened, Happened::TookLink("gate".into()));
}
