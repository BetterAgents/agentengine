//! Ground that is a list of heights.
use crate::common::{Scene, at, near};
use agentengine_core::{Vec2, Vec3};
use agentengine_physics::{Body, BodyKind, Character, Collider, Filter, Shape};
use agentengine_world::{Entity, Transform};

const SIDE: u32 = 33;

#[test]
fn a_ray_on_grid_lines_finds_the_same_ground_as_one_inside_a_cell() {
    let mut scene = Scene::new();
    // 1/192 is rounded. At x=1 the cell selected in unit space begins at x=1.0000005.
    scene.physics.add_heights("flat", Vec2::new(24., 32.), 193, &vec![0.; 193 * 257]);
    let shape = Shape::Model { name: "flat".into(), hull: false };
    let land = scene.add("land", at(0., 0., 0.), None, shape.into());
    scene.run(1);
    let filter = Filter::all();
    for x in [-1., 1., -0.99999, 1.00001, 0.] {
        let start = Vec3::new(x, 5., 0.);
        let hit = scene.physics.ray(start, Vec3::DOWN, 10., &filter).unwrap();
        assert_eq!((hit.entity, hit.normal), (land, Vec3::UP));
        near(hit.distance, 5., 1e-5);
        assert_eq!(scene.physics.ray_all(start, Vec3::DOWN, 10., &filter), [hit]);
    }
    assert!(scene.physics.ray(Vec3::new(12.001, 5., 0.), Vec3::DOWN, 10., &filter).is_none());
}

#[test]
fn a_turned_grid_corner_respects_filters_reach_and_closer_hits() {
    let mut scene = Scene::new();
    let heights = (0..193 * 193).map(|i| (i % 193) as f32 / 16. - 6.).collect();
    let shape = Shape::Heights { size: Vec2::splat(24.), columns: 193, heights };
    let place = at(7., 1., 3.).turned(Vec3::UP, 180.).scaled(Vec3::splat(2.));
    let land = scene.add("land", place, None, Collider::from(shape).on("ground"));
    let below = scene.add("below", at(5., -3., 1.), None, Collider::cuboid(Vec3::ONE));
    let above = scene.add("above", at(5., 6., 1.), None, Collider::ball(0.5).sensor());
    scene.run(1);
    let start = Vec3::new(5., 10., 1.);
    let ray = |filter| scene.physics.ray(start, Vec3::DOWN, 20., &filter).unwrap();
    let ground = ray(Filter::on("ground"));
    assert_eq!(ground.entity, land);
    near(ground.point.y, 2., 1e-5);
    assert!(ground.normal.distance_to(Vec3::new(0.5, 1., 0.).normalized()) < 1e-5);
    assert_eq!(ray(Filter::all()), ground);
    assert_eq!(ray(Filter::all().without(land)).entity, below);
    assert_eq!(ray(Filter::all().sensors()).entity, above);
    let all = scene.physics.ray_all(start, Vec3::DOWN, 20., &Filter::all().sensors());
    assert_eq!(all.iter().map(|hit| hit.entity).collect::<Vec<_>>(), [above, land, below]);
    assert_eq!(scene.physics.ray_all(start, Vec3::DOWN, 20., &Filter::on("ground")), [ground]);
    assert!(scene.physics.ray_all(start, Vec3::DOWN, 7., &Filter::all()).is_empty());
    assert!(scene.physics.ray(start, Vec3::DOWN, 7., &Filter::all()).is_none());
}

/// 64 x 64 metres with a cell of two metres.
fn hills() -> (Scene, Entity) {
    let mut scene = Scene::new();
    let height = |i: u32| ((i % SIDE * 7 + i / SIDE * 5) % 9) as f32 * 0.15 + (i % SIDE) as f32 * 0.2;
    let heights: Vec<f32> = (0..SIDE * SIDE).map(height).collect();
    scene.physics.add_heights("hills", Vec2::splat(64.), SIDE, &heights);
    let shape = Shape::Model { name: "hills".into(), hull: false };
    let land = scene.add("land", at(0., 1., 0.), None, Collider { shape, ..Collider::default() });
    (scene, land)
}

#[test]
fn replacing_a_model_reaches_unchanged_colliders() {
    let (mut scene, land) = hills();
    scene.run(2);
    let version = scene.world.version::<Collider>();
    scene.physics.add_heights("hills", Vec2::splat(64.), 3, &[2.; 9]);
    scene.physics.sync(&mut scene.world);
    assert_eq!(scene.world.version::<Collider>(), version);
    assert_eq!(scene.physics.heights(land).unwrap().heights, [2.; 9]);
}

#[test]
fn heights_are_rows_from_north_to_south() {
    let (mut scene, land) = hills();
    scene.run(1);
    // The fourth from the west in the third row from the north.
    let hit = scene.physics.ray(Vec3::new(-26., 50., -28.), Vec3::DOWN, 100., &Filter::default()).unwrap();
    assert_eq!(hit.entity, land);
    near(hit.point.y, 1. + ((3 * 7 + 2 * 5) % 9) as f32 * 0.15 + 0.6, 1e-3);
    // They come back in the same order, for a mesh to walk on.
    let found = scene.physics.heights(land).unwrap();
    assert_eq!((found.columns, found.size, found.place.origin), (SIDE, Vec2::splat(64.), Vec3::new(0., 1., 0.)));
    near(found.heights[2 * SIDE as usize + 3], hit.point.y - 1., 1e-3);
}

#[test]
fn the_nearest_place_is_found_from_near_and_far() {
    let (mut scene, land) = hills();
    let post = scene.add("post", at(3., 9., 3.), None, Collider::ball(0.5));
    scene.run(1);
    let (physics, all) = (&scene.physics, Filter::default());
    let ground = physics.surface(land).unwrap();
    let flat = |place: Vec3| Vec3::new(place.x, 0., place.z);
    let places = [[5., 3., 5.], [-20.3, 14., 7.7], [30., 60., -40.], [3., 11., 3.4], [-8., 2., 0.1]];
    for (i, from) in places.map(Vec3::from).into_iter().enumerate() {
        let hit = physics.closest(from, 200., &all).unwrap();
        // None of the corners is nearer, and the place is on the ground.
        let corner =
            ground.points.iter().map(|point| f64::from(point.distance_to(from) as f32)).fold(f64::MAX, f64::min);
        assert!(f64::from(hit.distance) <= corner + 1e-3, "{i}: {hit:?}, {corner}");
        assert_eq!(hit.entity, if i == 3 { post } else { land }, "{i}");
        if hit.entity == land {
            let below =
                physics.ray(flat(hit.point) + Vec3::UP * 80., Vec3::DOWN, 100., &all.clone().without(post)).unwrap();
            near(below.point.y, hit.point.y, 2e-2);
        }
        // What is out of reach does not count.
        assert_eq!(physics.closest(from, hit.distance + 0.01, &all), Some(hit), "{i}");
        assert_eq!(physics.closest(from, hit.distance - 0.01, &all), None, "{i}");
    }
    assert_eq!(physics.closest(Vec3::UP * 30., f32::INFINITY, &all.without(post)).unwrap().entity, land);
}

#[test]
fn bodies_and_characters_stay_on_top_of_it() {
    let (mut scene, _) = hills();
    let ball = scene.add("ball", at(5., 12., 5.), Some(Body::dynamic()), Collider::ball(0.4));
    let heroes: Vec<Entity> = (0..16)
        .map(|i| {
            let hero = scene.world.spawn(&format!("hero-{i}"));
            let (x, z) = ((i % 4) as f32 * 9. - 13.5, (i / 4) as f32 * 9. - 13.5);
            scene.world.with(hero, at(x, 12., z)).with(hero, Character::default());
            hero
        })
        .collect();
    for step in 0..600 {
        for (i, hero) in heroes.iter().enumerate() {
            let turn = i as f32 + (step / 120) as f32 * 1.9;
            scene.world.get_mut::<Character>(*hero).unwrap().walk = Vec3::new(turn.cos() * 2., 0., turn.sin() * 2.);
        }
        scene.run(1);
    }
    let physics = scene.physics.clone();
    for hero in heroes {
        let character = scene.world.get::<Character>(hero).unwrap();
        assert!(character.on_ground, "{:?}", scene.place(hero));
    }
    assert!(scene.place(ball).y > 0.);
    // A shape that nobody names any more goes, and a copy still has it.
    scene.physics.keep_models(|name| name != "hills");
    assert!(!scene.physics.has_model("hills") && physics.has_model("hills"));
}

/// The next level brings a world with as many colliders as the last one had.
#[test]
fn the_ground_of_another_world_is_taken_over() {
    let ground = |bump: f32| {
        let mut heights = vec![0.; 33 * 33];
        // Between those that are looked at in every step.
        heights[16 * 33 + 17] = bump;
        let mut scene = Scene::new();
        let shape = agentengine_physics::Shape::Heights { size: Vec2::splat(64.), columns: 33, heights };
        scene.add("land", at(0., 0., 0.), None, shape.into());
        scene
    };
    let (mut scene, next) = (ground(0.), ground(5.));
    scene.run(1);
    scene.world = next.world;
    scene.run(1);
    let hit = scene.physics.ray(Vec3::new(2., 50., 0.), Vec3::DOWN, 100., &Filter::default()).unwrap();
    near(hit.point.y, 5., 1e-3);
}

/// Ground and a mesh are hollow, so a ray from below or from within does not begin in them.
#[test]
fn a_place_under_ground_or_in_a_wall_is_buried_and_one_in_a_room_or_a_car_is_not() {
    let corners = |half: f32| {
        let side = |bit: usize| if bit == 0 { -half } else { half };
        (0..8).map(|i| Vec3::new(side(i & 1), side(i & 2), side(i & 4))).collect::<Vec<_>>()
    };
    // Counterclockwise from outside.
    let faces = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let outward: Vec<[u32; 3]> = faces.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]).collect();
    let inward = outward.iter().map(|[a, b, c]| [*a, *c, *b]).collect();
    let block = Shape::Mesh { points: corners(2.), triangles: outward };
    let room = Shape::Mesh { points: corners(2.), triangles: inward };
    let ground = Shape::Heights { size: Vec2::new(20., 20.), columns: 3, heights: vec![0.; 9] };
    let cube = Shape::Box { size: Vec3::splat(3.) };
    let below = Vec3::new(0.3, -2., 0.4);
    // Turned upside down it is the ceiling of a cave.
    let mut cave = Scene::new();
    cave.add("ceiling", Transform::default().turned(Vec3::RIGHT, 180.), None, ground.clone().into());
    cave.physics.sync(&mut cave.world);
    assert_eq!(cave.physics.buried(below), None);
    for (name, shape, kind, place, is_in) in [
        ("under the ground", ground.clone(), None, below, true),
        ("on a line of the ground", ground.clone(), None, Vec3::DOWN * 2., true),
        ("on the ground", ground.clone(), None, -below, false),
        ("in a mesh", block.clone(), None, Vec3::new(0.3, 0.2, 0.4), true),
        ("beside a mesh", block, None, Vec3::RIGHT * 2.5, false),
        ("in a room", room, None, Vec3::new(0.3, 0.2, 0.4), false),
        ("in a box", cube.clone(), Some(BodyKind::Fixed), Vec3::ZERO, true),
        ("in a car", cube.clone(), Some(BodyKind::Dynamic), Vec3::ZERO, false),
        ("in a lift", cube, Some(BodyKind::Kinematic), Vec3::ZERO, false),
    ] {
        let mut scene = Scene::new();
        let body = kind.map(|kind| Body { kind, ..Body::default() });
        let thing = scene.add("thing", Transform::default(), body, shape.into());
        scene.physics.sync(&mut scene.world);
        assert_eq!(scene.physics.buried(place), is_in.then_some(thing), "{name}");
    }
}

/// A level that was mirrored as a whole: balls and boxes lie on its ground as on that of the level itself, and come through
/// that of a model from below.
#[test]
fn bodies_stay_on_top_of_mirrored_ground() {
    let (size, columns) = (Vec2::splat(20.), 11);
    let heights: Vec<f32> =
        (0..11 * 9).map(|i| ((i % 11) as f32 * 0.7).sin() * ((i / 11) as f32 * 1.1).cos() * 0.4).collect();
    let mut wrong = Vec::new();
    for signs in 0..8 {
        let [x, y, z] = [1, 2, 4].map(|bit| if signs & bit == 0 { 1. } else { -1f32 });
        for (is_model, is_part) in [(false, false), (false, true), (true, false), (true, true)] {
            // Two of them are half a turn, with the open side of a model above.
            if is_model && is_part && y < 0. && x * z < 0. {
                continue;
            }
            let mut scene = Scene::new();
            scene.physics.add_heights("hills", size, columns, &heights);
            let shape = if is_model {
                Shape::Model { name: "hills".into(), hull: false }
            } else {
                Shape::Heights { size, columns, heights: heights.clone() }
            };
            let mirrored = Transform { scale: Vec3::new(x, y, z), ..Transform::default() };
            let land = scene.add("land", if is_part { at(0., 0., 0.) } else { mirrored }, None, shape.into());
            if is_part {
                let level = scene.world.spawn("level");
                scene.world.with(level, mirrored).attach(land, Some(level)).unwrap();
            }
            let things: Vec<Entity> = (0..49)
                .map(|i| {
                    let place = at((i % 7) as f32 * 2.6 - 7.8, 2.5, (i / 7) as f32 * 2.6 - 7.8);
                    let shape = if i % 2 == 0 { Collider::ball(0.3) } else { Collider::cuboid(Vec3::splat(0.5)) };
                    scene.add(&format!("thing-{i}"), place, Some(Body::dynamic()), shape)
                })
                .collect();
            // Whatever rolls over the edge of the ground falls beside it.
            let mut through = std::collections::BTreeSet::new();
            for _ in 0..300 {
                scene.run(1);
                let is_below = |at: Vec3| at.y < -0.5 && at.x.abs() < 9.5 && at.z.abs() < 9.5;
                through.extend(things.iter().copied().filter(|thing| is_below(scene.place(*thing))));
            }
            let comes = scene.add("comes", at(1., -2., 1.), Some(Body::dynamic()), Collider::ball(0.2));
            scene.world.get_mut::<Body>(comes).unwrap().velocity = Vec3::UP * 12.;
            let highest = (0..40).fold(-2f32, |most, _| {
                scene.run(1);
                most.max(scene.place(comes).y)
            });
            if is_model && highest < 1. {
                wrong.push(format!("{x} {y} {z}, part {is_part}: {highest} from below"));
            }
            if !through.is_empty() {
                wrong.push(format!("{x} {y} {z}, model {is_model}, part {is_part}: {} of 49", through.len()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
