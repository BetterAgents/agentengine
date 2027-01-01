//! Walkers and what a scene puts in their way: links, areas, colliders, and bodies that move.
use super::*;
use crate::nav::{Walker, WalkerState};
use crate::{WalkArea, WalkLink};

fn world(host: &mut Host<Parts>) -> &mut World {
    &mut host.session.state.game.world
}
/// Where an entity is, seen from above: `(x, z)` in space.
fn place(host: &mut Host<Parts>, name: &str) -> Vec2 {
    let world = world(host);
    let entity = world.find(name).unwrap();
    let flat = world.get::<Transform2>(entity).map(|place| place.position);
    flat.unwrap_or_else(|| {
        let at = world.global(entity).origin;
        Vec2::new(at.x, at.z)
    })
}
/// Walk for a while. Gives every place of the walker, and the links that it took.
fn walk(host: &mut Host<Parts>, ticks: u32) -> (Vec<Vec2>, Vec<String>) {
    let (mut way, mut links) = (Vec::new(), Vec::new());
    for _ in 0..ticks {
        step(host, 1);
        way.push(place(host, "walker"));
        let world = world(host);
        let walker = world.get::<Walker>(world.find("walker").unwrap()).unwrap();
        if let WalkerState::Link { name, .. } = &walker.state
            && links.last() != Some(name)
        {
            links.push(name.clone());
        }
    }
    (way, links)
}
/// How near a way comes to a rectangle around a middle.
fn gap(way: &[Vec2], middle: Vec2, size: Vec2) -> f64 {
    let out = |at: &Vec2| ((*at - middle).abs() - size / 2.).max(Vec2::ZERO).length();
    way.iter().map(out).fold(f64::INFINITY, f64::min)
}
/// The same again gives the same.
fn repeats(host: &mut Host<Parts>) {
    let replay = host.session.recorded().unwrap();
    let check = agentengine_sim::check::<State<Parts>>(&replay).unwrap();
    assert!(check.difference.is_none(), "{:?}", check.difference);
}

/// Two floors with a gap between them, a plank over it and a swamp on the straight way to it.
const GAP: &str = r##"
[entities.sky]
sky = {}
[entities.eye]
at = [0, 14, 9]
transform.rotation = [-60, 0, 0]
camera = {}
[entities.near]
at = [-5, -0.1, 0]
mesh.box.size = [8, 0.2, 8]
solid = {}
[entities.far]
at = [5, -0.1, 0]
mesh.box.size = [8, 0.2, 8]
solid = {}
[entities.plank]
at = [-1.5, 0, 0]
link = { to = [3, 0, 0], area = "plank" }
[entities.swamp]
at = [-4.5, 0, 0]
area = { size = [2, 1, 5], cost = 9 }
[entities.walker]
at = [-8, 0, 0]
walker = { goal.point = [8, 0, 0] }
"##;

#[test]
fn links_and_areas_come_from_a_scene_file() {
    let (_folder, mut host) = game(GAP);
    step(&mut host, 1);
    let ways = host.take(&with(&["nav"])).unwrap();
    keep(&ways, "ways-gap");
    let (way, links) = walk(&mut host, 420);
    assert_eq!(faults(&host), Vec::<String>::new());
    assert_eq!(links, ["plank"]);
    assert!(place(&mut host, "walker").distance_to(Vec2::new(8., 0.)) < 0.3, "{:?}", way.last());
    let swamp = (Vec2::new(-4.5, 0.), Vec2::new(2., 5.));
    assert!(gap(&way, swamp.0, swamp.1) > 0., "it goes around the swamp");
    repeats(&mut host);

    // The way back, without the swamp, and then without the plank.
    let world = world(&mut host);
    let (swamp_entity, plank) = (world.find("swamp").unwrap(), world.find("plank").unwrap());
    world.remove::<WalkArea>(swamp_entity);
    let walker = world.find("walker").unwrap();
    world.get_mut::<Walker>(walker).unwrap().go(Vec3::new(-8., 0., 0.));
    let (way, links) = walk(&mut host, 420);
    assert_eq!(links, ["plank"]);
    assert!(gap(&way, swamp.0, swamp.1) == 0., "nothing is there any more");
    let world = &mut host.session.state.game.world;
    world.get_mut::<WalkLink>(plank).unwrap().open = false;
    world.get_mut::<Walker>(walker).unwrap().go(Vec3::new(8., 0., 0.));
    let (_, links) = walk(&mut host, 60);
    assert!(links.is_empty());
    let told = faults(&host).join("\n");
    assert!(told.contains("walker `walker`") && told.contains("two islands"), "{told}");
}

#[test]
fn a_link_into_the_air_is_told_with_the_nearest_ground() {
    let (_folder, mut host) = game(&GAP.replace("to = [3, 0, 0]", "to = [3, 5, 0]"));
    step(&mut host, 40);
    let told = faults(&host);
    let about: Vec<_> = told.iter().filter(|text| text.contains("link `plank`")).collect();
    assert!(about.len() == 1 && about[0].contains("no ground near its end at (1.5, 5, 0)"), "{told:?}");
    // It works as soon as there is ground.
    let plank = world(&mut host).find("plank").unwrap();
    world(&mut host).get_mut::<WalkLink>(plank).unwrap().to = Vec3::new(3., 0., 0.);
    assert_eq!(walk(&mut host, 400).1, ["plank"]);
}

/// A flat world without any tiles, seen from above.
const YARD: &str = r##"
[entities.eye]
at = [3, 0]
camera2 = { height = 12 }
[entities.wall]
at = [3, 0]
shape2 = { form.rect.size = [1, 6], fill = "#888888" }
solid = {}
[entities.post]
at = [3, 4.5]
shape2 = { form.circle.radius = 0.9, fill = "#888888" }
solid = {}
[entities.walker]
at = [0, 1]
shape2 = { form.circle.radius = 0.35, fill = "#ffcc44" }
walker = { goal.point = [6, 1, 0], radius = 0.35 }
"##;

#[test]
fn a_flat_walker_goes_around_solid_shapes_without_a_tile_map() {
    let (_folder, mut host) = game(YARD);
    step(&mut host, 1);
    let ways = host.take(&with(&["nav"])).unwrap();
    keep(&ways, "ways-yard");
    let (way, _) = walk(&mut host, 300);
    assert_eq!(faults(&host), Vec::<String>::new());
    assert!(way.last().unwrap().distance_to(Vec2::new(6., 1.)) < 0.2, "{:?}", way.last());
    let near = gap(&way, Vec2::new(3., 0.), Vec2::new(1., 6.));
    assert!(near > 0.25 && near < 0.6, "{near}");
    // The gap beside the post is too narrow, so it goes around the lower end.
    assert!(way.iter().any(|at| at.y < -3.), "{way:?}");
    repeats(&mut host);

    // Far away from where it began, and another wall there.
    let size = host.session.state.game.navigation2.grid.size();
    let world = world(&mut host);
    let (walker, wall) = (world.find("walker").unwrap(), world.find("wall").unwrap());
    world.get_mut::<Walker>(walker).unwrap().go(Vec2::new(30., 1.));
    world.get_mut::<Transform2>(wall).unwrap().position = Vec2::new(20., 1.);
    let (way, _) = walk(&mut host, 700);
    assert!(host.session.state.game.navigation2.grid.size().x > size.x);
    assert!(way.last().unwrap().distance_to(Vec2::new(30., 1.)) < 0.2, "{:?}", way.last());
    assert!(gap(&way, Vec2::new(20., 1.), Vec2::new(1., 6.)) > 0.25);
    assert_eq!(faults(&host), Vec::<String>::new());
}

/// Rooms of tiles with a barrel in the lower door, and mud in the upper one.
const ROOMS: &str = r##"
[entities.eye]
at = [6, 3.5]
camera2 = { height = 8 }
[entities.level]
at = [0, 0]
solid = {}
[entities.level.tilemap]
sets = ["blocks"]
[[entities.level.tilemap.layers]]
cells.legend = { X = "stone" }
cells.rows = [
    "XXXXXXXXXXXX",
    "X....X.....X",
    "X..........X",
    "X....X.....X",
    "X..........X",
    "X....X.....X",
    "XXXXXXXXXXXX",
]
[entities.barrel]
at = [5.5, 2.5]
shape2 = { form.circle.radius = 0.4, fill = "#aa6633", layer = 1 }
solid = {}
[entities.mud]
at = [5.5, 4.5]
area = { size = [1, 1, 1], cost = 3 }
[entities.walker]
at = [2.5, 1.5]
shape2 = { form.circle.radius = 0.3, fill = "#ffcc44", layer = 1 }
solid = {}
character2 = { gravity_scale = 0 }
walker = { goal.point = [9.5, 1.5, 0], radius = 0.3 }
"##;

#[test]
fn a_flat_walker_goes_around_what_stands_between_the_tiles() {
    let through = |way: &[Vec2], y: f32| way.iter().any(|at| (at.x - 5.5).abs() < 0.2 && (at.y - y).abs() < 0.5);
    let (_folder, mut host) = game(ROOMS);
    step(&mut host, 1);
    let ways = host.take(&with(&["nav"])).unwrap();
    keep(&ways, "ways-rooms");
    let (way, _) = walk(&mut host, 420);
    assert_eq!(faults(&host), Vec::<String>::new());
    assert!(way.last().unwrap().distance_to(Vec2::new(9.5, 1.5)) < 0.2, "{:?}", way.last());
    assert!(through(&way, 4.5) && !through(&way, 2.5), "the barrel closes the short way");
    // Somebody takes the barrel away.
    let world = world(&mut host);
    let (walker, barrel) = (world.find("walker").unwrap(), world.find("barrel").unwrap());
    world.despawn(barrel);
    world.get_mut::<Walker>(walker).unwrap().go(Vec2::new(2.5, 1.5));
    let (way, _) = walk(&mut host, 420);
    assert!(through(&way, 2.5) && !through(&way, 4.5));
    assert!(way.last().unwrap().distance_to(Vec2::new(2.5, 1.5)) < 0.2, "{:?}", way.last());
}

#[test]
fn tile_maps_too_far_from_each_other_leave_a_flat_walker_without_a_way() {
    let far = "[entities.far]\nat = [9000, 9000]\n[entities.far.tilemap]\nsets = [\"blocks\"]\n\
               [[entities.far.tilemap.layers]]\ncells.rows = [\"0\"]\n";
    let (_folder, mut host) = game(&format!("{ROOMS}{far}"));
    step(&mut host, 100);
    let told = faults(&host);
    let about: Vec<_> = told.iter().filter(|text| text.contains("nobody can walk on the tile maps")).collect();
    assert!(about.len() == 1 && about[0].contains("of `level`, `far` there are 9001 x 9001 cells"), "{told:?}");
    assert!(place(&mut host, "walker").distance_to(Vec2::new(2.5, 1.5)) < 0.1);
    let world = world(&mut host);
    let (walker, far) = (world.find("walker").unwrap(), world.find("far").unwrap());
    let state = &world.get::<Walker>(walker).unwrap().state;
    assert!(matches!(state, WalkerState::Stuck(crate::nav::Stuck::NoPath(_))), "{state:?}");
    // Nearer to each other there is a way again.
    world.get_mut::<Transform2>(far).unwrap().position = Vec2::new(30., 0.);
    let (way, _) = walk(&mut host, 600);
    assert!(way.last().unwrap().distance_to(Vec2::new(9.5, 1.5)) < 0.2, "{:?}", way.last());
}

/// The nearest that the walker gets to an entity while both move.
fn nearest(host: &mut Host<Parts>, other: &str, ticks: u32) -> f64 {
    let mut near = f64::INFINITY;
    for _ in 0..ticks {
        step(host, 1);
        near = near.min(place(host, "walker").distance_to(place(host, other)));
    }
    near
}

#[test]
fn what_moves_is_in_the_way_too() {
    // A cart comes from the other side on the same line. The one who walks makes room, the cart does not.
    let space = r##"
        [entities.ground]
        at = [0, -0.1, 0]
        solid = {}
        mesh.box.size = [80, 0.2, 12]
        [entities.cart]
        at = [6, 0.5, 0]
        mesh.box.size = [2, 1, 1]
        solid = {}
        body = { kind = "Kinematic", velocity = [-1.5, 0, 0] }
        [entities.walker]
        at = [-6, 0, 0]
        walker = { goal.point = [7, 0, 0] }
    "##;
    let flat = r##"
        [entities.cart]
        at = [6, 0]
        shape2.form.rect.size = [2, 1]
        solid = {}
        body2 = { kind = "Kinematic", velocity = [-1.5, 0] }
        [entities.walker]
        at = [-6, 0]
        walker = { goal.point = [7, 0, 0] }
    "##;
    for (name, scene) in [("space", space), ("flat", flat)] {
        let (_folder, mut host) = game(scene);
        let near = nearest(&mut host, "cart", 330);
        assert!(near > 0.8, "{name}: it walks through the cart: {near}");
        let end = place(&mut host, "walker");
        assert!(end.distance_to(Vec2::new(7., 0.)) < 0.3, "{name}: {end:?}");
        assert_eq!(faults(&host), Vec::<String>::new(), "{name}");
        repeats(&mut host);
        // Who wants to get to the cart does not go around it, but up to its edge.
        let world = world(&mut host);
        let (walker, cart) = (world.find("walker").unwrap(), world.find("cart").unwrap());
        world.get_mut::<Walker>(walker).unwrap().go(cart);
        let near = nearest(&mut host, "cart", 900);
        assert!((0.8..1.6).contains(&near), "{name}: {near}");
    }
}

#[test]
fn a_crate_that_came_to_rest_is_a_wall_until_it_moves_again() {
    let (_folder, mut host) = game(
        r##"
        [entities.ground]
        at = [0, -0.1, 0]
        solid = {}
        mesh.box.size = [30, 0.2, 12]
        [entities.crate]
        at = [0, 2, 0]
        mesh.box.size = [1, 2, 4]
        solid = {}
        body = {}
        [entities.walker]
        at = [-6, 0, 0]
        walker = {}
        "##,
    );
    step(&mut host, 240);
    let pieces = |host: &Host<Parts>| host.session.state.game.navigation.mesh.pieces().len();
    assert_eq!(pieces(&host), 2);
    let walker = world(&mut host).find("walker").unwrap();
    world(&mut host).get_mut::<Walker>(walker).unwrap().go(Vec3::new(6., 0., 0.));
    let (way, _) = walk(&mut host, 330);
    assert!(gap(&way, Vec2::ZERO, Vec2::new(1., 4.)) > 0.3);
    assert!(way.last().unwrap().distance_to(Vec2::new(6., 0.)) < 0.2, "{:?}", way.last());
    // Somebody who is sent to it gets to its side.
    let body = world(&mut host).find("crate").unwrap();
    world(&mut host).get_mut::<Walker>(walker).unwrap().go(body);
    let (way, _) = walk(&mut host, 200);
    let near = gap(&way[199..], Vec2::ZERO, Vec2::new(1., 4.));
    assert!(near > 0.3 && near < 0.6, "{near}");
    world(&mut host).get_mut::<Body>(body).unwrap().velocity = Vec3::new(0., 6., 0.);
    step(&mut host, 20);
    assert_eq!(pieces(&host), 1);
    assert_eq!(faults(&host), Vec::<String>::new());
}

/// `cargo test -p agentengine-game --release --lib -- --ignored ways_time --nocapture`
#[test]
#[ignore = "measures"]
fn ways_time() {
    let mut flat = String::from("[entities.eye]\nat = [0, 0]\ncamera2 = {}\n");
    let mut space =
        String::from("[entities.eye]\nat = [0, 9, 9]\ncamera = {}\n[entities.ground]\nat = [50, -0.1, 50]\n");
    space += "mesh.box.size = [104, 0.2, 104]\nsolid = {}\n";
    for i in 0..400 {
        let (x, y) = (i % 20 * 5, i / 20 * 5);
        let moving = i % 8 == 0;
        let (kind, speed) = if moving { ("Kinematic", 0.2) } else { ("Dynamic", 0.) };
        flat += &format!(
            "[entities.crate-{i}]\nat = [{x}, {y}]\nshape2.form.rect.size = [2, 1.3]\nsolid = {{}}\n\
             body2 = {{ kind = \"{kind}\", velocity = [{speed}, 0], gravity_scale = 0 }}\n"
        );
        space += &format!(
            "[entities.crate-{i}]\nat = [{x}, 0.5, {y}]\nmesh.box.size = [2, 1, 1.3]\nsolid = {{}}\n\
             body = {{ kind = \"{kind}\", velocity = [{speed}, 0, 0] }}\n"
        );
    }
    for i in 0..50 {
        let (a, b, end) = (i * 2, 98 - i * 2, i % 10 * 10);
        flat += &format!("[entities.w-{i}]\nat = [{a}.5, 2.5]\nwalker.goal.point = [{b}, {end}.5, 0]\n");
        space += &format!("[entities.w-{i}]\nat = [{a}.5, 0, 2.5]\nwalker.goal.point = [{b}, 0, {end}.5]\n");
    }
    for (name, scene) in [("flat", flat), ("space", space)] {
        let (_folder, mut host) = game(&scene);
        step(&mut host, 1);
        let game = &mut host.session.state.game;
        let mut times = Vec::new();
        for tick in 0..600 {
            let start = std::time::Instant::now();
            if name == "flat" {
                let art = crate::sprite::Art::default();
                game.navigation2.look(&game.world, &art, tick);
                std::hint::black_box(crate::walking::passing2(&game.world));
            } else {
                game.navigation.look(&game.world, &game.physics, tick);
                std::hint::black_box(crate::walking::passing(&game.world, &game.physics));
            }
            times.push(start.elapsed().as_secs_f64() * 1000.);
            game.physics.step(&mut game.world);
            game.physics2.step(&mut game.world);
        }
        let (due, others): (Vec<_>, Vec<_>) = times.iter().enumerate().partition(|(tick, _)| tick % 15 == 0);
        let mean = |list: &[(usize, &f64)]| list.iter().map(|(_, time)| **time).sum::<f64>() / list.len() as f64;
        let most = times[1..].iter().copied().fold(0., f64::max);
        println!("{name}: each tick {:.3} ms, each 15th {:.2} ms, the longest {most:.2} ms", mean(&others), mean(&due));
    }
}

/// A house of two wings, whose origin is in its yard where nobody gets to, and a rock.
const HOUSE: &str = r##"
[entities.sky]
sky = {}
[entities.eye]
at = [0, 24, 14]
transform.rotation = [-60, 0, 0]
camera = {}
[entities.floor]
at = [0, -0.1, 0]
mesh.box.size = [40, 0.2, 30]
solid = {}
[entities.house]
at = [6, 0, 0]
[entities.west]
parent = "house"
at = [-2, 1.5, 0]
mesh.box.size = [2, 3, 8]
solid = {}
[entities.east]
parent = "house"
at = [2, 1.5, 0]
mesh.box.size = [4, 3, 8]
solid = {}
[entities.rock]
at = [-10, 0, -8]
mesh.ball.radius = 3
solid = {}
[entities.walker]
at = [-12, 0, 3]
walker = { goal.entity = "house" }
[entities.other]
at = [-2, 0, 8]
walker = { goal.entity = "rock" }
[entities.squad]
group = { goal.point = [-4, 0, 0] }
"##;

#[test]
fn a_walker_goes_to_the_edge_of_a_house_and_a_rock() {
    let (_folder, mut host) = game(HOUSE);
    let soldiers: Vec<_> = (0..12)
        .map(|i| {
            let world = world(&mut host);
            let (one, squad) = (world.spawn("soldier"), world.find("squad").unwrap());
            let at = Vec3::new(-16. + (i % 4) as f32, 0., 10. + (i / 4) as f32);
            world.with(one, Transform::at(at)).with(one, Walker::default().with_goal(squad));
            one
        })
        .collect();
    step(&mut host, 600);
    assert_eq!(faults(&host), Vec::<String>::new());
    // The wall of the west wing is at 3, and the rock is as wide at the height of the feet.
    assert!(place(&mut host, "walker").distance_to(Vec2::new(2.5, 3.)) < 0.3, "{:?}", place(&mut host, "walker"));
    let rock = place(&mut host, "other").distance_to(Vec2::new(-10., -8.));
    assert!((3.2..4.).contains(&rock), "{rock}");
    let world = world(&mut host);
    assert!(soldiers.iter().all(|one| world.get::<Walker>(*one).unwrap().has_arrived()));
    let squad = world.get::<crate::nav::Group>(world.find("squad").unwrap()).unwrap();
    assert!(squad.has_arrived() && squad.there == 12);
    repeats(&mut host);
}

#[test]
fn many_who_cannot_get_there_are_one_line_in_the_log() {
    let (_folder, mut host) = game(HOUSE);
    step(&mut host, 1);
    for i in 0..40 {
        let world = world(&mut host);
        let one = world.spawn("soldier");
        let at = Vec3::new(-16. + (i % 10) as f32, 0., 6. + (i / 10) as f32);
        let speed = 3. + i as f32 * 0.01;
        world.with(one, Transform::at(at)).with(one, Walker::new(speed, 0.4).with_goal(Vec3::new(60., 0., 0.)));
        // They come one after the other, so each look finds others.
        step(&mut host, 15);
    }
    let told = faults(&host);
    assert!(told.len() == 1 && told[0].contains("nothing to walk on near the goal"), "{told:?}");
}

#[test]
fn a_flat_group_stands_before_a_house_where_no_tiles_are() {
    let yard = YARD.replace("goal.point = [6, 1, 0]", "goal.entity = \"wall\"");
    let (_folder, mut host) = game(&yard);
    step(&mut host, 120);
    assert!(place(&mut host, "walker").distance_to(Vec2::new(2.1, 1.)) < 0.2, "{:?}", place(&mut host, "walker"));
    let goal = Vec2::new(-20., -4.);
    let world = world(&mut host);
    let who: Vec<_> = (0..30)
        .map(|i| {
            let one = world.spawn("soldier");
            let at = Vec2::new(-4. - (i % 6) as f32, (i / 6) as f32);
            world.with(one, Transform2::at(at)).with(one, Walker::new(4., 0.35));
            one
        })
        .collect();
    let id = crate::nav::Group::to(goal).send(world, &who);
    step(&mut host, 480);
    assert_eq!(faults(&host), Vec::<String>::new());
    let world = self::world(&mut host);
    let group = world.get::<crate::nav::Group>(id).unwrap();
    assert!(group.has_arrived() && group.there == 30, "{group:?}");
    let far = who.iter().map(|one| world.get::<Transform2>(*one).unwrap().position.distance_to(goal));
    assert!(far.fold(0., f64::max) < 5.);
}
