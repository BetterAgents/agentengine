//! Groups with one order: do they come together, does everybody find a place, and does a save change anything?
use agentengine_core::{Aabb, Basis, Transform3D, Vec2, Vec2i, Vec3};
use agentengine_nav::*;
use agentengine_reflect::{Reader, load_with, save, state_hash};
use agentengine_world::{Entity, Transform, Transform2, Types, World};
use std::sync::Arc;

const TICK: f64 = 1. / 30.;

fn v(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0., z)
}
fn all_types() -> Types {
    let mut all = Types::new();
    types(all.add::<Transform>().add::<Transform2>());
    all
}
fn block(x: f32, z: f32, wide: f32, deep: f32) -> Piece {
    Piece::block(Aabb::new(v(x, z), Vec3::new(wide, 3., deep)))
}
/// A field of 60 by 30 metres, and what stands on it.
fn field(more: &[Piece]) -> NavMesh {
    let floor = Piece::block(Aabb::new(Vec3::new(0., -1., 0.), Vec3::new(60., 1., 30.)));
    let pieces = std::iter::once(&floor).chain(more).enumerate().map(|(i, piece)| (format!("{i}"), piece.clone()));
    NavMesh::build(NavSettings::default(), pieces).unwrap()
}
/// A wall across the field with a gate of 2.4 metres in the middle.
fn gate() -> [Piece; 2] {
    [block(29., 0., 2., 13.8), block(29., 16.2, 2., 13.8)]
}
/// The same as cells.
fn cells() -> Grid {
    let mut grid = Grid::new(120, 60).with_cell_size(0.5).with_origin(Vec2::new(0., -30.)).with_radius(0.4);
    for cell in grid.cells().filter(|cell| (58..62).contains(&cell.x) && !(28..32).contains(&cell.y)) {
        grid.block(cell);
    }
    grid
}
/// So many walkers in rows of 8 from a corner on.
fn squad(world: &mut World, count: usize, corner: Vec3) -> Vec<Entity> {
    (0..count)
        .map(|i| {
            let at = corner + v((i / 8) as f32 * 1.3, (i % 8) as f32 * 1.3);
            let one = world.spawn("soldier");
            world.with(one, Transform::at(at)).with(one, Walker::new(4., 0.4));
            one
        })
        .collect()
}
fn at(world: &World, one: Entity) -> Vec3 {
    world.get::<Transform>(one).unwrap().position
}
fn group(world: &World, id: Entity) -> &Group {
    world.get::<Group>(id).unwrap()
}
/// When each walker arrived, until the group has. Everything that happened is added to `events`.
fn run(world: &mut World, ground: &dyn Ground, id: Entity, most: f64, events: &mut Vec<Event>) -> Vec<f64> {
    let mut times = Vec::new();
    for tick in 0..(most / TICK) as u32 {
        let now = navigate(world, ground, TICK);
        let came = now.iter().filter(|event| event.entity != id && event.happened == Happened::Arrived);
        times.extend(came.map(|_| f64::from(tick) * TICK));
        events.extend(now);
        if group(world, id).has_arrived() {
            return times;
        }
    }
    let late = world.all::<Walker>().filter(|(_, walker)| !walker.has_arrived()).map(|(one, _)| at(world, one));
    panic!("after {most} seconds {:?} with {:?}", group(world, id).state, late.collect::<Vec<_>>());
}
/// The smallest distance between two of them.
fn nearest(world: &World, who: &[Entity]) -> f64 {
    let pairs = who.iter().enumerate().flat_map(|(i, a)| who[..i].iter().map(move |b| (*a, *b)));
    pairs.map(|(a, b)| at(world, a).distance_to(at(world, b))).fold(f64::MAX, f64::min)
}

#[test]
fn a_group_comes_through_a_gate_and_stands_there_together() {
    for ground in [&field(&gate()) as &dyn Ground, &cells()] {
        let mut world = World::with_types(all_types());
        let who = squad(&mut world, 40, v(3., 3.));
        let id = Group::to(v(50., 15.)).facing(v(0., -1.)).send(&mut world, &who);
        let mut events = Vec::new();
        let times = run(&mut world, ground, id, 40., &mut events);
        assert!((40..45).contains(&times.len()) && times[36] - times[4] < 3., "{times:?}");
        assert_eq!((group(&world, id).members, group(&world, id).there), (40, 40));
        assert_eq!(events.last(), Some(&Event { entity: id, happened: Happened::Arrived }));
        // The last ones turn around.
        (0..30).for_each(|_| assert_eq!(navigate(&mut world, ground, TICK), []));
        // In rows of 9 that look to -Z, each at a place of its own.
        let all: Vec<Vec3> = who.iter().map(|one| at(&world, *one)).collect();
        let size = |axis: fn(&Vec3) -> f32| {
            all.iter().map(axis).fold(f32::MIN, f32::max) - all.iter().map(axis).fold(f32::MAX, f32::min)
        };
        let (wide, deep) = (size(|at| at.x), size(|at| at.z));
        assert!((9.3..10.2).contains(&wide) && (4.5..5.3).contains(&deep), "{wide} {deep}");
        assert!(nearest(&world, &who) > 1., "{}", nearest(&world, &who));
        let faces = who.iter().all(|one| world.get::<Transform>(*one).unwrap().forward().z < -0.9);
        assert!(faces);
        // Then they stand still.
        for _ in 0..60 {
            assert_eq!(navigate(&mut world, ground, TICK), []);
        }
        assert!(who.iter().zip(all).all(|(one, before)| at(&world, *one).distance_to(before) < 0.1));
    }
}

#[test]
fn it_is_as_fast_as_the_slowest_or_as_it_is_told() {
    let ground = field(&[]);
    let mut all = Vec::new();
    for speed in [None, Some(1.)] {
        let mut world = World::with_types(all_types());
        let who = squad(&mut world, 16, v(3., 10.));
        world.get_mut::<Walker>(who[5]).unwrap().speed = 2.;
        let id = Group { speed, ..Group::to(v(50., 15.)) }.send(&mut world, &who);
        for tick in 0..270 {
            navigate(&mut world, &ground, TICK);
            let ahead = who.iter().map(|one| at(&world, *one).x);
            let (first, last) = (ahead.clone().fold(0., f32::max), ahead.fold(f32::MAX, f32::min));
            assert!(tick < 90 || first - last < 6., "one is {} ahead of another", first - last);
        }
        all.push(at(&world, who[5]).x);
        assert_eq!(group(&world, id).state, GroupState::Moving);
    }
    assert!((15.0..22.).contains(&all[0]) && (9.0..13.).contains(&all[1]), "{all:?}");
}

#[test]
fn places_fit_the_ground_and_what_stands_there() {
    // In the gate, in a corner, and where a cart and somebody else stand.
    let ground = field(&gate());
    for goal in [v(30., 15.), v(0.5, 0.5), v(45., 20.)] {
        let mut world = World::with_types(all_types());
        let cart = world.spawn("cart");
        world.with(cart, Transform::at(v(45., 20.))).with(cart, Obstacle::new(1.5));
        let other = world.spawn("other");
        world.with(other, Transform::at(v(45., 17.5))).with(other, Walker::default());
        let who = squad(&mut world, 24, v(15., 5.));
        let order = Group::to(goal);
        let places = order.places(&ground, 24, 0.4);
        assert!(places.len() == 24 && places.iter().all(|at| ground.nearest(*at).unwrap().distance_to(*at) < 0.1));
        let id = order.send(&mut world, &who);
        run(&mut world, &ground, id, 40., &mut Vec::new());
        assert!(nearest(&world, &who) > 0.75, "{goal:?} {}", nearest(&world, &who));
        for one in &who {
            let at = at(&world, *one);
            assert!(at.distance_to(goal) < 12., "{at:?} is far from {goal:?}");
            assert!(at.distance_to(v(45., 20.)) > 1.8 && at.distance_to(self::at(&world, other)) > 0.75, "{at:?}");
        }
        // They go around it, at most it makes a step aside.
        assert!(self::at(&world, other).distance_to(v(45., 17.5)) < 1.2);
    }
}

/// Something takes a place while they are already on their way to it.
#[test]
fn nobody_walks_for_ever_to_a_place_that_is_full() {
    let ground = field(&[]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 12, v(15., 10.));
    let id = Group::to(v(30., 15.)).send(&mut world, &who);
    while group(&world, id).state == GroupState::Moving && at(&world, who[0]).x < 26. {
        navigate(&mut world, &ground, TICK);
    }
    let cart = world.spawn("cart");
    world.with(cart, Transform::at(v(30., 15.))).with(cart, Obstacle::new(1.));
    run(&mut world, &ground, id, 15., &mut Vec::new());
}

#[test]
fn who_has_a_lower_rank_stands_in_front() {
    let ground = field(&[]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 24, v(5., 10.));
    // Those who stand in front at the beginning are archers.
    let archers = &who[12..];
    archers.iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().rank = 1);
    let id = Group::to(v(40., 15.)).facing(v(1., 0.)).wide(6.).send(&mut world, &who);
    run(&mut world, &ground, id, 30., &mut Vec::new());
    let last = who[..12].iter().map(|one| at(&world, *one).x).fold(f32::MAX, f32::min);
    assert!(archers.iter().all(|one| at(&world, *one).x < last + 0.2));
}

#[test]
fn members_come_and_go_and_a_save_changes_nothing() {
    for ground in [&field(&gate()) as &dyn Ground, &cells()] {
        let mut world = World::with_types(all_types());
        let who = squad(&mut world, 30, v(3., 3.));
        let more = squad(&mut world, 4, v(20., 20.));
        let first = Group::to(v(20., 15.)).send(&mut world, &who);
        let id = Group::to(v(48., 12.)).send(&mut world, &who);
        assert!(!world.contains(first) && world.contains(id), "nobody is in the first one any more");
        let mut other: Option<World> = None;
        for tick in 0..1200 {
            for world in std::iter::once(&mut world).chain(&mut other) {
                match tick {
                    100 => who[..4].iter().for_each(|one| assert!(world.despawn(*one))),
                    150 => more.iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().go(id)),
                    200 => world.get_mut::<Walker>(who[9]).unwrap().go(v(3., 27.)),
                    1000 => world.get_mut::<Walker>(who[9]).unwrap().go(id),
                    _ => {}
                }
            }
            let events = navigate(&mut world, ground, TICK);
            if let Some(other) = &mut other {
                assert_eq!(events, navigate(other, ground, TICK));
                assert_eq!(state_hash(&world), state_hash(other), "tick {tick}");
            }
            if tick % 130 == 60 {
                let given = Reader::tolerant().give(Arc::new(all_types()));
                let (again, notes): (World, _) = load_with(&save(&world), given).unwrap();
                assert!(notes.is_empty(), "{notes:?}");
                other = Some(again);
            }
            if tick == 999 {
                assert!(group(&world, id).has_arrived() && group(&world, id).members == 29);
                assert!(at(&world, who[9]).distance_to(v(3., 27.)) < 0.2);
            }
        }
        run(&mut world, ground, id, 15., &mut Vec::new());
        assert_eq!((group(&world, id).members, group(&world, id).there), (30, 30));
        assert!(nearest(&world, &world.all::<Walker>().map(|(one, _)| one).collect::<Vec<_>>()) > 0.75);
        // All of them leave.
        world.all::<Walker>().map(|(one, _)| one).collect::<Vec<_>>().into_iter().for_each(|one| {
            world.get_mut::<Walker>(one).unwrap().stop();
        });
        navigate(&mut world, ground, TICK);
        assert_eq!((group(&world, id).state, group(&world, id).members), (GroupState::Idle, 0));
    }
}

#[test]
fn a_group_goes_near_a_goal_without_a_way_and_says_so_once() {
    let mut ground = field(&[block(29., 0., 2., 30.)]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 16, v(5., 10.));
    let id = Group::to(v(50., 15.)).send(&mut world, &who);
    let why = Stuck::NoPath(NoPath::Islands);
    let events: Vec<_> = (0..600).flat_map(|_| navigate(&mut world, &ground, TICK)).collect();
    let told: Vec<_> = events.iter().filter(|event| event.entity == id).map(|event| event.happened.clone()).collect();
    assert_eq!(told, [Happened::Stuck(why)]);
    assert!(who.iter().all(|one| (18.0..29.).contains(&at(&world, *one).x)));
    let faults = explain(&world, &ground);
    assert!(faults.len() == 1 && faults[0].cause.starts_with("group `group`: start and goal are"), "{faults:?}");
    // A gate opens.
    ground.remove("1");
    run(&mut world, &ground, id, 30., &mut Vec::new());
    assert!(explain(&world, &ground).is_empty());
}

#[test]
fn a_group_goes_over_a_hill_and_stands_on_its_slope() {
    let high =
        |x: usize, z: usize| 3. * (1. - ((x as f32 - 30.) / 14.).powi(2) - ((z as f32 - 15.) / 14.).powi(2)).max(0.);
    let heights = (0..31).flat_map(|z| (0..61).map(move |x| high(x, z))).collect();
    let hill = Piece::heights(Transform3D::new(Basis::IDENTITY, v(30., 15.)), Vec2::new(60., 30.), 61, heights);
    let ground = NavMesh::build(NavSettings::default(), [("hill", hill)]).unwrap();
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 24, v(3., 10.));
    let id = Group::to(ground.nearest(Vec3::new(38., 2., 15.)).unwrap()).send(&mut world, &who);
    let times = run(&mut world, &ground, id, 30., &mut Vec::new());
    assert!(times[21] - times[2] < 3., "{times:?}");
    for one in &who {
        let (at, near) = (at(&world, *one), ground.nearest(at(&world, *one)).unwrap());
        assert!((at.y - near.y).abs() < 0.1 && at.distance_to(Vec3::new(38., 2., 15.)) < 6., "{at:?} {near:?}");
    }
    assert!(nearest(&world, &who) > 0.9);
}

#[test]
fn a_group_takes_a_ladder_one_after_the_other() {
    let mut ground = field(&[block(29., 0., 2., 30.)]);
    ground.put_link("ladder", Link::new(v(28., 15.), v(32., 15.))).unwrap();
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 10, v(15., 10.));
    let id = Group::to(v(45., 15.)).send(&mut world, &who);
    let mut events = Vec::new();
    run(&mut world, &ground, id, 40., &mut events);
    assert_eq!(events.iter().filter(|event| event.happened == Happened::TookLink("ladder".to_owned())).count(), 10);
}

#[test]
fn a_group_in_a_flat_game_walks_on_its_map() {
    let grid = {
        let mut grid = Grid::new(40, 20).with_radius(0.4);
        (0..20).filter(|y| !(8..12).contains(y)).for_each(|y| assert!(grid.block(Vec2i::new(20, y))));
        grid
    };
    let mut world = World::with_types(all_types());
    let who: Vec<Entity> = (0..20)
        .map(|i| {
            let one = world.spawn("soldier");
            let at = Vec2::new(2. + (i / 5) as f32 * 1.2, 2. + (i % 5) as f32 * 1.2);
            world.with(one, Transform2::at(at)).with(one, Walker::new(4., 0.4));
            one
        })
        .collect();
    let order = Group::to(Vec2::new(32., 14.)).facing(Vec3::new(0., 1., 0.));
    let places = order.places(&grid, 20, 0.4);
    let id = order.send(&mut world, &who);
    run(&mut world, &grid, id, 30., &mut Vec::new());
    for one in who {
        let at = world.get::<Transform2>(one).unwrap().position;
        let at = Vec3::new(at.x, at.y, 0.);
        assert!(places.iter().any(|place| place.distance_to(at) < 0.3), "{at:?} is at none of {places:?}");
    }
}

/// A house of 8 by 6 metres, whose origin is in its middle.
const HOUSE: Aabb = Aabb { position: Vec3::new(26., 0., 12.), size: Vec3::new(8., 3., 6.) };

fn with_house(world: &mut World) -> Entity {
    let house = world.spawn("house");
    world.with(house, Transform::at(v(30., 15.)));
    house
}

#[test]
fn whoever_goes_to_a_house_goes_to_its_edge() {
    let mesh = field(&[Piece::block(HOUSE)]);
    let mut grid = Grid::new(120, 60).with_cell_size(0.5).with_origin(Vec2::new(0., -30.)).with_radius(0.4);
    for cell in grid.cells().filter(|cell| (52..68).contains(&cell.x) && (24..36).contains(&cell.y)) {
        grid.block(cell);
    }
    let edge = |world: &World, entity: Entity, from: Vec3| {
        (world.label(entity) == "house").then(|| from.clamp(HOUSE.position, HOUSE.position + HOUSE.size))
    };
    for ground in [&mesh as &dyn Ground, &grid] {
        for edge in [None, Some(&edge as &Edge)] {
            let options = Options { edge, ..Options::default() };
            let mut world = World::with_types(all_types());
            let house = with_house(&mut world);
            let starts = [v(5., 14.), v(55., 16.), v(31., 2.), v(28., 28.)];
            let sides = [v(26., 14.), v(34., 16.), v(31., 12.), v(28., 18.)];
            let who = starts.map(|start| {
                let one = world.spawn("one");
                world.with(one, Transform::at(start)).with(one, Walker::new(4., 0.4).with_goal(house));
                one
            });
            let events: Vec<_> = (0..400).flat_map(|_| navigate_with(&mut world, ground, TICK, &options)).collect();
            // Without an edge they go as near as they can, and say that the middle of the house is no ground.
            let end = if edge.is_some() { Happened::Arrived } else { Happened::Stuck(Stuck::NoPath(NoPath::NoGoal)) };
            assert!(events.len() == 4 && events.iter().all(|event| event.happened == end), "{events:?}");
            for (one, side) in who.into_iter().zip(sides) {
                let at = at(&world, one);
                let any = at.clamp(HOUSE.position, HOUSE.position + HOUSE.size);
                let (side, far) = if edge.is_some() { (side, 0.8) } else { (any, 1.6) };
                assert!(at.distance_to(side) < far, "{at:?} is not at {side:?}");
            }
            assert_eq!(explain_with(&world, ground, &options).len(), usize::from(edge.is_none()));
        }
    }
}

#[test]
fn many_gather_at_one_side_of_a_house_and_a_group_stands_before_it() {
    let ground = field(&[Piece::block(HOUSE)]);
    let edge = |_: &World, _: Entity, from: Vec3| Some(from.clamp(HOUSE.position, HOUSE.position + HOUSE.size));
    let options = Options { edge: Some(&edge), ..Options::default() };
    let mut world = World::with_types(all_types());
    let house = with_house(&mut world);
    let who = squad(&mut world, 30, v(3., 3.));
    who.iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().go(house));
    let step = |world: &mut World| navigate_with(world, &ground, TICK, &options);
    (0..900).for_each(|_| drop(step(&mut world)));
    let all: Vec<_> = world.all::<Walker>().map(|(one, walker)| (at(&world, one), walker.state.clone())).collect();
    assert!(all.iter().all(|(_, state)| *state == WalkerState::Arrived), "{all:?}");

    let id = Group::to(house).send(&mut world, &who);
    (0..300).for_each(|_| drop(step(&mut world)));
    assert!(group(&world, id).has_arrived());
    let look = who.iter().filter(|one| {
        let place = world.get::<Transform>(**one).unwrap();
        flat(place.forward()).dot(flat(v(30., 15.) - place.position)) > 0.
    });
    assert!(look.count() == 30, "they do not look at the house");
}

#[test]
fn one_cause_is_one_line() {
    let ground = field(&[block(29., 0., 2., 30.)]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 30, v(3., 3.));
    for (i, one) in who.iter().enumerate() {
        world.get_mut::<Walker>(*one).unwrap().go(if i < 27 { v(50., 15.) } else { v(-90., 15.) });
    }
    navigate(&mut world, &ground, TICK);
    let told: Vec<_> = explain(&world, &ground).into_iter().map(|fault| fault.cause).collect();
    let names = |from: usize| [world.label(who[from]), world.label(who[from + 1]), world.label(who[from + 2])];
    let ([a, b, _], [x, y, z]) = (names(0), names(27));
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].starts_with(&format!("walkers `{a}`, `{b}` and 25 more: start and goal are on two")), "{told:?}");
    assert!(told[1].starts_with(&format!("walkers `{x}`, `{y}` and `{z}`: there is nothing to walk on")), "{told:?}");
}

/// `only` leaves some out for a while, for example those who sleep or are far away.
#[test]
fn who_was_away_during_an_order_gets_a_new_place() {
    let ground = field(&[]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 24, v(3., 3.));
    // So far apart that they get out between those who stay.
    let id = Group { gap: Some(2.5), ..Group::to(v(20., 15.)) }.send(&mut world, &who);
    run(&mut world, &ground, id, 30., &mut Vec::new());
    let away = who[4..].to_vec();
    let only = |one: Entity, _: &Walker| !away.contains(&one);
    let options = Options { only: Some(&only), ..Options::default() };
    world.get_mut::<Group>(id).unwrap().go(v(50., 15.));
    (0..300).for_each(|_| drop(navigate_with(&mut world, &ground, TICK, &options)));
    assert_eq!((group(&world, id).members, group(&world, id).there), (4, 4));
    // All are back, with numbers and places from before.
    navigate(&mut world, &ground, TICK);
    assert!(!group(&world, id).has_arrived(), "24 are not there when 4 are");
    run(&mut world, &ground, id, 30., &mut Vec::new());
    assert_eq!(group(&world, id).there, 24);
    assert!(who.iter().all(|one| at(&world, *one).x > 40.) && nearest(&world, &who) > 0.9);
}

#[test]
fn strange_numbers_in_an_order_do_no_harm() {
    let ground = field(&gate());
    let odd = [f32::NAN, f32::INFINITY, -1., 0.];
    for (i, number) in odd.into_iter().enumerate() {
        let mut world = World::with_types(all_types());
        let who = squad(&mut world, 12, v(3., 10.));
        who.iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().radius = if i == 3 { 0. } else { 0.4 });
        let order = Group { wide: Some(number), gap: Some(number), ..Group::to(v(50., 15.)) };
        let order = Group { speed: Some(number), facing: Some(Vec3::new(number, 0., number)), ..order };
        let id = order.send(&mut world, &who);
        (0..600).for_each(|_| drop(navigate(&mut world, &ground, TICK)));
        assert!(who.iter().all(|one| at(&world, *one).is_finite()), "{number}");
        assert!(number == 0. || number == -1. || group(&world, id).has_arrived(), "{number}");
    }
}

#[test]
fn whoever_follows_somebody_in_the_air_goes_on_when_he_lands() {
    let ground = field(&[]);
    let mut world = World::with_types(all_types());
    let bird = world.spawn("bird");
    world.with(bird, Transform::at(Vec3::new(40., 20., 15.)));
    let one = world.spawn("one");
    world.with(one, Transform::at(v(5., 15.))).with(one, Walker::new(4., 0.4).with_goal(bird));
    let id = Group::to(Vec3::new(40., 20., 15.)).send(&mut world, &squad(&mut World::new(), 0, Vec3::ZERO));
    let two = world.spawn("two");
    world.with(two, Transform::at(v(5., 5.))).with(two, Walker::new(4., 0.4).with_goal(id));
    (0..400).for_each(|_| drop(navigate(&mut world, &ground, TICK)));
    assert!(!world.get::<Walker>(one).unwrap().has_arrived(), "it is not at a bird 20 metres above it");
    assert_eq!(group(&world, id).state, GroupState::Stuck(Stuck::NoPath(NoPath::NoGoal)));
    world.get_mut::<Transform>(bird).unwrap().position = v(20., 25.);
    (0..400).for_each(|_| drop(navigate(&mut world, &ground, TICK)));
    assert!(world.get::<Walker>(one).unwrap().has_arrived() && at(&world, one).distance_to(v(20., 25.)) < 2.);
}

#[test]
fn one_on_a_roof_holds_nobody_up() {
    // A box without a way down, just where the middle of the group is.
    let ground = field(&[block(9., 14., 2., 2.)]);
    let mut world = World::with_types(all_types());
    let who: Vec<Entity> = [v(6., 11.), v(6., 19.)].into_iter().flat_map(|at| squad(&mut world, 4, at)).collect();
    for (i, one) in who.iter().enumerate() {
        world.get_mut::<Transform>(*one).unwrap().position =
            v(6. + (i % 4) as f32 * 2.7, if i < 4 { 11. } else { 19. });
    }
    let roof = world.spawn("roof");
    world.with(roof, Transform::at(Vec3::new(10., 3., 15.))).with(roof, Walker::new(4., 0.4));
    let all: Vec<Entity> = who.iter().copied().chain([roof]).collect();
    let id = Group::to(v(40., 15.)).send(&mut world, &all);
    (0..600).for_each(|_| drop(navigate(&mut world, &ground, TICK)));
    assert!(who.iter().all(|one| world.get::<Walker>(*one).unwrap().has_arrived()), "{:?}", group(&world, id));
    assert!(at(&world, roof).y > 2.);
}

#[test]
fn a_place_is_free_again_when_its_owner_gets_another_order() {
    let ground = field(&[]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 24, v(3., 3.));
    let id = Group::to(v(30., 15.)).send(&mut world, &who[..12]);
    run(&mut world, &ground, id, 30., &mut Vec::new());
    let before: Vec<Vec3> = who[..12].iter().map(|one| at(&world, *one)).collect();
    who[..12].iter().for_each(|one| world.get_mut::<Walker>(*one).unwrap().go(v(50., 25.)));
    let next = Group::to(v(30., 15.)).send(&mut world, &who[12..]);
    run(&mut world, &ground, next, 40., &mut Vec::new());
    let middle = |all: &[Vec3]| all.iter().fold(Vec3::ZERO, |sum, at| sum + *at) * (1. / all.len() as f64);
    let now: Vec<Vec3> = who[12..].iter().map(|one| at(&world, *one)).collect();
    assert!(middle(&before).distance_to(middle(&now)) < 1., "{:?} {:?}", middle(&before), middle(&now));
}

/// Somebody builds every two seconds, far from the way.
#[test]
fn building_does_not_let_a_group_wait_for_ever() {
    let grounds: Vec<NavMesh> = (0..2)
        .map(|i| {
            field(&[
                block(2. + i as f32, 26., 2., 2.),
                block(6., 1., 0.4, 6.),
                block(10., 1., 0.4, 6.),
                block(6., 1., 4., 0.4),
                block(6., 6.6, 4., 0.4),
            ])
        })
        .collect();
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 9, v(3., 12.));
    // A quarter of them is in a cage.
    let caged = squad(&mut world, 3, v(8., 2.5));
    let all: Vec<Entity> = who.iter().copied().chain(caged).collect();
    Group::to(v(50., 15.)).send(&mut world, &all);
    (0..1200).for_each(|tick| drop(navigate(&mut world, &grounds[tick / 60 % 2], TICK)));
    assert!(who.iter().all(|one| world.get::<Walker>(*one).unwrap().has_arrived()));
}

#[test]
fn groups_with_one_cause_are_one_line_and_none_follows_itself() {
    let ground = field(&[block(29., 0., 2., 30.)]);
    let mut world = World::with_types(all_types());
    let who = squad(&mut world, 24, v(3., 3.));
    let two: Vec<Entity> = who.chunks(8).take(2).map(|all| Group::to(v(50., 15.)).send(&mut world, all)).collect();
    let own = Group::to(who[20]).send(&mut world, &who[16..]);
    // Work for nobody is still work for one in each tick.
    let options = Options { work: 0, ..Options::default() };
    (0..20).for_each(|_| drop(navigate_with(&mut world, &ground, TICK, &options)));
    let told: Vec<_> = explain(&world, &ground).into_iter().map(|fault| fault.cause).collect();
    let [a, b, own] = [two[0], two[1], own].map(|id| world.label(id));
    assert!(told.iter().any(|told| told.starts_with(&format!("groups `{a}` and `{b}`: start and goal"))), "{told:?}");
    assert!(told.contains(&format!("group `{own}`: its goal is one of its own members")), "{told:?}");
}
