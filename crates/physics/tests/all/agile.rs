//! Swimming, climbing, ledges.
use crate::common::{Scene, at, near};
use agentengine_core::{Quat, Vec2, Vec3};
use agentengine_physics::{
    Agile, Body, Character, Climbable, Collider, Ladder, Mode, Physics, Pool, Shape, Surroundings,
};
use agentengine_reflect::{Reader, load_with, save, state_hash};
use agentengine_world::{Entity, Transform, Types, World};
use std::sync::Arc;

const AHEAD: Vec3 = Vec3::new(0., 0., -4.);
const RIGHT: Vec3 = Vec3::new(4., 0., 0.);
const DOWN: Vec3 = Vec3::new(0., -2., -2.);

fn hero(scene: &mut Scene, x: f32, y: f32, z: f32) -> Entity {
    let collider = Collider::capsule(0.3, 1.8).at(Vec3::new(0., 0.9, 0.));
    let hero = scene.add("hero", at(x, y, z), None, collider);
    scene.world.with(hero, Character::default()).with(hero, Agile::default());
    hero
}
fn block(scene: &mut Scene, name: &str, place: [f32; 3], size: [f32; 3]) -> Entity {
    let [x, y, z] = size;
    scene.add(name, at(place[0], place[1], place[2]), None, Collider::cuboid(Vec3::new(x, y, z)))
}
fn mode(scene: &Scene, hero: Entity) -> Mode {
    scene.world.get::<Agile>(hero).unwrap().mode
}
fn walk(scene: &mut Scene, hero: Entity, way: Vec3) {
    scene.world.get_mut::<Character>(hero).unwrap().walk = way;
}
fn jump(scene: &mut Scene, hero: Entity) {
    scene.world.get_mut::<Character>(hero).unwrap().jump = 5.;
}
/// Until it is in this mode, or for at most so many steps.
fn until(scene: &mut Scene, hero: Entity, wanted: Mode, most: usize) {
    let mut seen = Vec::new();
    for _ in 0..most {
        scene.run(1);
        let now = mode(scene, hero);
        if now == wanted {
            return;
        }
        if seen.last() != Some(&now) {
            seen.push(now);
        }
    }
    panic!("never {wanted:?} but {seen:?}, at {:?}", scene.place(hero));
}
/// Until it is that far ahead.
fn until_near(scene: &mut Scene, hero: Entity, z: f32) {
    (0..90).find(|_| {
        scene.run(1);
        scene.place(hero).z <= z
    });
}
/// Deep water with its surface at 0 for z below 0, down to `bed`.
fn lake(bed: f32, flow: Vec3) -> impl Fn(&World, Vec3) -> Option<Pool> {
    move |_, at| (at.z < 0. && at.y <= 0. && at.y >= bed).then_some(Pool { height: 0., flow })
}
fn swim(scene: &mut Scene, water: &dyn Fn(&World, Vec3) -> Option<Pool>, steps: usize) {
    for _ in 0..steps {
        scene.physics.step_in(&mut scene.world, &Surroundings { water: Some(water), ..Default::default() });
        assert_eq!(scene.physics.problems(), []);
    }
}

#[test]
fn who_uses_none_of_it_walks_exactly_as_before() {
    let run = |agile: bool| {
        let mut scene = Scene::with_floor();
        block(&mut scene, "step", [0., 0.1, -3.], [2., 0.2, 2.]);
        block(&mut scene, "wall", [0., 2., -6.], [9., 4., 1.]);
        let hero = hero(&mut scene, 0., 0.5, 0.);
        if !agile {
            scene.world.remove::<Agile>(hero);
        }
        let mut places = Vec::new();
        for tick in 0..240 {
            walk(&mut scene, hero, if tick < 150 { AHEAD } else { RIGHT });
            scene.run(1);
            places.push((scene.place_of(hero), scene.world.get::<Character>(hero).unwrap().clone()));
        }
        places
    };
    assert!(run(true) == run(false));
}

#[test]
fn a_ladder_leads_up_to_the_floor_at_its_top_and_down_again() {
    let mut scene = Scene::with_floor();
    block(&mut scene, "roof", [0., 2., -4.], [6., 4., 4.]);
    let ladder = scene.world.spawn("ladder");
    scene.world.with(ladder, at(0., 0., -2.)).with(ladder, Ladder { size: Vec2::new(0.5, 4.) });
    let hero = hero(&mut scene, 0.1, 0., 0.);
    walk(&mut scene, hero, AHEAD);
    until(&mut scene, hero, Mode::Ladder, 60);
    scene.run(40);
    assert!(scene.place(hero).y > 0.7, "it climbs: {:?}", scene.place(hero));
    until(&mut scene, hero, Mode::PullUp, 200);
    until(&mut scene, hero, Mode::Free, 120);
    scene.run(10);
    near(scene.place(hero).y, 4., 0.03);
    assert!(scene.world.get::<Character>(hero).unwrap().on_ground);
    // Turned around and over the edge: it holds on to the ladder instead of falling.
    walk(&mut scene, hero, -AHEAD);
    until(&mut scene, hero, Mode::Ladder, 120);
    let mut lowest = f32::INFINITY;
    while mode(&scene, hero) == Mode::Ladder {
        let before = scene.place(hero).y;
        scene.run(1);
        lowest = lowest.min(scene.place(hero).y - before);
        assert!(scene.place(hero).y > -0.1);
    }
    assert!(lowest > -0.05, "never faster than it climbs: {lowest}");
    scene.run(20);
    near(scene.place(hero).y, 0., 0.03);
}

#[test]
fn a_ladder_on_something_that_moves_and_turns_takes_somebody_along() {
    let mut scene = Scene::new();
    let lift = scene.add("lift", at(0., 0., 0.), Some(Body::kinematic()), Collider::cuboid(Vec3::new(2., 6., 2.)));
    scene.body(lift).velocity = Vec3::new(0.5, 0.3, 0.);
    scene.body(lift).spin = Vec3::new(0., 40., 0.);
    let ladder = scene.world.spawn("ladder");
    scene.world.with(ladder, at(0., -3., 1.)).with(ladder, Ladder { size: Vec2::new(0.5, 6.) });
    scene.world.attach(ladder, Some(lift)).unwrap();
    let hero = hero(&mut scene, 0., -1., 1.5);
    walk(&mut scene, hero, AHEAD);
    until(&mut scene, hero, Mode::Ladder, 10);
    walk(&mut scene, hero, Vec3::ZERO);
    scene.run(30);
    let seen = |scene: &Scene| scene.world.global(ladder).affine_inverse() * scene.place(hero);
    let before = seen(&scene);
    for _ in 0..200 {
        scene.run(1);
        assert_eq!(mode(&scene, hero), Mode::Ladder);
        assert!(before.distance_to(seen(&scene)) < 0.02, "{before:?} {:?}", seen(&scene));
    }
}

#[test]
fn only_what_is_climbable_is_a_wall_to_climb_and_it_leads_over_the_top() {
    for climbable in [false, true] {
        let mut scene = Scene::with_floor();
        let cliff = block(&mut scene, "cliff", [0., 2.5, -3.], [6., 5., 4.]);
        if climbable {
            scene.world.insert(cliff, Climbable::default());
        }
        let hero = hero(&mut scene, 0., 0., 0.);
        walk(&mut scene, hero, AHEAD);
        scene.run(60);
        assert_eq!(mode(&scene, hero), if climbable { Mode::Wall } else { Mode::Free });
        if climbable {
            until(&mut scene, hero, Mode::PullUp, 300);
            until(&mut scene, hero, Mode::Free, 120);
            scene.run(10);
            near(scene.place(hero).y, 5., 0.03);
        }
    }
}

/// Walk as with a stick that is held to one side, whatever the wall does.
fn aside(scene: &mut Scene, hero: Entity, side: f32, steps: usize) {
    for _ in 0..steps {
        let way = scene.world.get::<Agile>(hero).unwrap().steer(Vec2::new(side, 0.), Vec3::ZERO);
        walk(scene, hero, way);
        scene.run(1);
    }
}

#[test]
fn a_wall_goes_on_around_outer_and_inner_corners() {
    let mut scene = Scene::with_floor();
    for (place, size) in [([0., 3., -3.], [4., 6., 4.]), ([5., 3., -5.], [6., 6., 2.])] {
        let part = block(&mut scene, "rock", place, size);
        scene.world.insert(part, Climbable::default());
    }
    let hero = hero(&mut scene, 1., 0., -0.5);
    walk(&mut scene, hero, AHEAD);
    until(&mut scene, hero, Mode::Wall, 30);
    scene.run(60);
    let high = scene.place(hero).y;
    // To the right, around the corner at x = 2, along that side and into the corner at z = -4, where the other begins.
    let mut ways = Vec::new();
    for _ in 0..300 {
        aside(&mut scene, hero, 1., 1);
        assert_eq!(mode(&scene, hero), Mode::Wall, "at {:?}", scene.place(hero));
        let away = scene.world.get::<Agile>(hero).unwrap().away;
        if ways.last().is_none_or(|last: &Vec3| last.dot(away) < 0.99) {
            ways.push(away);
        }
    }
    let end = scene.place(hero);
    assert!(end.x > 3., "around both corners: {end:?}, {ways:?}");
    near(end.z, -4. + 0.36, 0.05);
    near(end.y, high, 0.05);
}

/// A block whose top is 3.1 metres high, with its face at z = -2.
fn shelf(scene: &mut Scene) -> Entity {
    block(scene, "shelf", [0., 1.55, -4.], [6., 3.1, 4.])
}
fn hang(scene: &mut Scene, hero: Entity) {
    walk(scene, hero, AHEAD);
    scene.run(20);
    jump(scene, hero);
    until(scene, hero, Mode::Hang, 60);
    walk(scene, hero, Vec3::ZERO);
    scene.run(30);
}

#[test]
fn somebody_in_the_air_holds_on_to_a_ledge_and_pulls_itself_up() {
    let mut scene = Scene::with_floor();
    shelf(&mut scene);
    let hero = hero(&mut scene, 0., 0., -1.);
    hang(&mut scene, hero);
    let place = scene.place(hero);
    near(place.y, 3.1 - 1.05 * 1.8, 0.02);
    near(place.z, -2. + 0.36, 0.02);
    scene.run(120);
    assert_eq!(scene.place(hero), place, "it hangs still");
    jump(&mut scene, hero);
    until(&mut scene, hero, Mode::PullUp, 2);
    until(&mut scene, hero, Mode::Free, 120);
    scene.run(20);
    near(scene.place(hero).y, 3.1, 0.03);
    assert!(scene.place(hero).z < -2.);
}

#[test]
fn letting_go_falls_and_a_switch_or_a_mark_keeps_hands_off() {
    let mut scene = Scene::with_floor();
    let shelf = shelf(&mut scene);
    let hero = hero(&mut scene, 0., 0., -1.);
    hang(&mut scene, hero);
    scene.world.get_mut::<Character>(hero).unwrap().drop = true;
    walk(&mut scene, hero, AHEAD);
    scene.run(60);
    near(scene.place(hero).y, 0., 0.03);
    hang(&mut scene, hero);
    scene.world.get_mut::<Agile>(hero).unwrap().ledge = false;
    scene.run(1);
    assert_eq!(mode(&scene, hero), Mode::Free);
    scene.run(60);
    scene.world.insert(hero, Agile { marked: true, ..Agile::default() });
    for marked in [false, true] {
        if marked {
            scene.world.insert(shelf, Climbable { wall: false, ledge: true });
        }
        walk(&mut scene, hero, AHEAD);
        jump(&mut scene, hero);
        let held = (0..60).any(|_| {
            scene.run(1);
            mode(&scene, hero) == Mode::Hang
        });
        assert_eq!(held, marked);
        scene.run(20);
    }
}

#[test]
fn along_a_ledge_it_gets_around_corners_and_over_uneven_edges() {
    let mut scene = Scene::with_floor();
    shelf(&mut scene);
    // Inside the corner at x = 3, a little higher.
    block(&mut scene, "next", [6., 1.6, -5.], [6., 3.2, 2.]);
    let hero = hero(&mut scene, 1.5, 0., -1.);
    hang(&mut scene, hero);
    for _ in 0..330 {
        aside(&mut scene, hero, 1., 1);
        assert_eq!(mode(&scene, hero), Mode::Hang, "at {:?}", scene.place(hero));
    }
    let end = scene.place(hero);
    assert!(end.x > 4., "around both corners: {end:?}");
    near(end.y, 3.2 - 1.89, 0.03);
    near(end.z, -4. + 0.36, 0.03);
}

#[test]
fn a_ledge_that_rises_and_turns_takes_somebody_along() {
    let mut scene = Scene::with_floor();
    let lift = scene.add("lift", at(0., 1.55, -4.), Some(Body::kinematic()), Collider::cuboid(Vec3::new(4., 3.1, 4.)));
    let hero = hero(&mut scene, 0., 0., -1.);
    hang(&mut scene, hero);
    scene.body(lift).velocity = Vec3::new(0.3, 0.5, 0.);
    scene.body(lift).spin = Vec3::new(0., 30., 0.);
    let seen = |scene: &Scene| scene.world.global(lift).affine_inverse() * scene.place(hero);
    let before = seen(&scene);
    scene.run(240);
    assert_eq!(mode(&scene, hero), Mode::Hang);
    assert!(before.distance_to(seen(&scene)) < 0.03, "{before:?} {:?}", seen(&scene));
    jump(&mut scene, hero);
    until(&mut scene, hero, Mode::Free, 120);
    walk(&mut scene, hero, Vec3::ZERO);
    scene.run(30);
    assert_eq!(scene.world.get::<Character>(hero).unwrap().ground, Some(lift));
}

#[test]
fn under_a_low_ceiling_it_stays_at_the_ledge() {
    let mut scene = Scene::with_floor();
    shelf(&mut scene);
    block(&mut scene, "ceiling", [0., 4.7, -4.3], [6., 1., 4.]);
    let hero = hero(&mut scene, 0., 0., -1.);
    hang(&mut scene, hero);
    jump(&mut scene, hero);
    scene.run(60);
    assert_eq!(mode(&scene, hero), Mode::Hang);
    // Low enough it fits.
    scene.world.get_mut::<Character>(hero).unwrap().crouch = Some(0.8);
    scene.run(2);
    jump(&mut scene, hero);
    until(&mut scene, hero, Mode::Free, 200);
    scene.run(30);
    near(scene.place(hero).y, 3.1, 0.03);
}

#[test]
fn two_at_one_ledge_do_not_go_through_each_other() {
    let mut scene = Scene::with_floor();
    shelf(&mut scene);
    let one = hero(&mut scene, -1., 0., -1.);
    let other = hero(&mut scene, 1., 0., -1.);
    for hero in [one, other] {
        walk(&mut scene, hero, AHEAD);
    }
    scene.run(20);
    jump(&mut scene, one);
    jump(&mut scene, other);
    scene.run(40);
    for hero in [one, other] {
        walk(&mut scene, hero, Vec3::ZERO);
    }
    scene.run(30);
    for _ in 0..300 {
        for (hero, side) in [(one, 1.), (other, -1.)] {
            let way = scene.world.get::<Agile>(hero).unwrap().steer(Vec2::new(side, 0.), Vec3::ZERO);
            walk(&mut scene, hero, way);
        }
        scene.run(1);
    }
    assert_eq!((mode(&scene, one), mode(&scene, other)), (Mode::Hang, Mode::Hang));
    let apart = scene.place(other).x - scene.place(one).x;
    assert!((0.6..0.75).contains(&apart), "{apart}");
}

#[test]
fn what_is_chest_high_is_climbed_and_what_is_low_and_thin_vaulted() {
    for (size, place, wanted) in
        [([4., 1.5, 3.], [0., 0.75, -3.5], Mode::PullUp), ([4., 1., 0.3], [0., 0.5, -3.], Mode::Vault)]
    {
        let mut scene = Scene::with_floor();
        block(&mut scene, "thing", place, size);
        let hero = hero(&mut scene, 0., 0., 0.);
        walk(&mut scene, hero, AHEAD);
        while scene.place(hero).z > place[2] + size[2] / 2. + 1. {
            scene.run(1);
        }
        jump(&mut scene, hero);
        until(&mut scene, hero, wanted, 3);
        until(&mut scene, hero, Mode::Free, 90);
        scene.run(40);
        let end = scene.place(hero);
        if wanted == Mode::Vault {
            near(end.y, 0., 0.03);
            assert!(end.z < -3.5, "{end:?}");
        } else {
            near(end.y, 1.5, 0.03);
        }
    }
}

#[test]
fn it_falls_into_water_floats_and_walks_out_over_the_shore() {
    let mut scene = Scene::new();
    // A beach of 20 degrees that meets the surface at z = 0, and the bed.
    let turn = Quat::from_axis_angle(Vec3::RIGHT, (-20f64).to_radians());
    let beach = Transform { rotation: turn, ..at(0., -0.5, 0.) };
    scene.add("beach", beach, None, Collider::cuboid(Vec3::new(20., 1., 30.)));
    let water = lake(-20., Vec3::ZERO);
    let hero = hero(&mut scene, 0., 1., -8.);
    swim(&mut scene, &water, 300);
    assert_eq!(mode(&scene, hero), Mode::Swim);
    near(scene.place(hero).y, -0.82 * 1.8, 0.03);
    walk(&mut scene, hero, Vec3::new(0., 0., 3.));
    let mut swam = 0;
    for _ in 0..330 {
        swim(&mut scene, &water, 1);
        swam += usize::from(mode(&scene, hero) == Mode::Swim);
    }
    let character = scene.world.get::<Character>(hero).unwrap();
    assert!(character.on_ground && scene.place(hero).z > 1., "{swam} steps, {:?}", scene.place(hero));
}

#[test]
fn a_diver_gets_through_a_low_cave_and_comes_up_behind_it() {
    let mut scene = Scene::new();
    block(&mut scene, "bed", [0., -4.5, -20.], [20., 1., 60.]);
    // Between -4 and -3.2 it is open.
    block(&mut scene, "rock", [0., -0.6, -10.], [20., 5.2, 6.]);
    let water = lake(-20., Vec3::ZERO);
    let hero = hero(&mut scene, 0., -1.4, -3.);
    walk(&mut scene, hero, Vec3::new(0., -2., 0.));
    swim(&mut scene, &water, 200);
    assert_eq!(mode(&scene, hero), Mode::Dive);
    assert!(scene.world.get::<Agile>(hero).unwrap().under > 100);
    walk(&mut scene, hero, Vec3::new(0., 0., -3.));
    swim(&mut scene, &water, 320);
    assert!(scene.place(hero).z < -14., "{:?}", scene.place(hero));
    walk(&mut scene, hero, Vec3::new(0., 3., 0.));
    swim(&mut scene, &water, 300);
    assert_eq!(mode(&scene, hero), Mode::Swim);
    assert_eq!(scene.world.get::<Agile>(hero).unwrap().under, 0);
    let Shape::Capsule { height, .. } = scene.world.get::<Collider>(hero).unwrap().shape else { panic!() };
    near(height, 1.8, 0.);
    near(scene.place(hero).y, -0.82 * 1.8, 0.05);
}

#[test]
fn out_of_a_pool_it_pulls_itself_up_and_a_current_takes_it_along() {
    let mut scene = Scene::new();
    block(&mut scene, "edge", [0., -5., 5.], [40., 10.6, 10.]);
    let water = lake(-20., Vec3::new(0.5, 0., 0.));
    let hero = hero(&mut scene, 0., -1.4, -3.);
    swim(&mut scene, &water, 240);
    let x = scene.place(hero).x;
    assert!((1.5..2.1).contains(&x), "{x}");
    walk(&mut scene, hero, -AHEAD);
    swim(&mut scene, &water, 300);
    near(scene.place(hero).y, 0.3, 0.03);
}

#[test]
fn who_holds_still_keeps_its_place() {
    let mut scene = Scene::with_floor();
    shelf(&mut scene);
    let hero = hero(&mut scene, 0., 0., -1.);
    hang(&mut scene, hero);
    let (place, before) = (scene.place(hero), scene.world.get::<Agile>(hero).unwrap().clone());
    jump(&mut scene, hero);
    for _ in 0..30 {
        scene.physics.step_in(&mut scene.world, &Surroundings { still: &[hero], ..Default::default() });
    }
    assert_eq!(scene.place(hero), place);
    assert_eq!(scene.world.get::<Agile>(hero).unwrap().mode, before.mode);
}

/// Saved as text and loaded again.
fn again(scene: &Scene) -> (World, Physics) {
    let mut all = Types::new();
    agentengine_physics::types(all.add::<Transform>());
    let all = Arc::new(all);
    let (world, notes) =
        load_with::<World>(&save(&scene.world), Reader::tolerant().give(all.clone())).expect("the world");
    assert_eq!(notes, [""; 0]);
    let (physics, notes) = load_with::<Physics>(&save(&scene.physics), Reader::tolerant().give(all)).unwrap();
    assert_eq!(notes, [""; 0]);
    (world, physics)
}

#[test]
fn a_file_saved_in_any_mode_goes_on_in_the_same_way() {
    let water = lake(-9., Vec3::new(0.2, 0., 0.));
    let mut modes = std::collections::BTreeSet::new();
    // On a lift that rises and turns, by a ladder, at a ledge, over a fence and through the water.
    for (start, way) in [
        ([0., 0., -1.], AHEAD),
        ([2.8, 0., 3.2], AHEAD),
        ([9., 0., -1.], AHEAD),
        ([-9., -1., -3.], DOWN),
        ([12.5, 0., -1.], AHEAD),
    ] {
        let mut scene = Scene::new();
        block(&mut scene, "floor", [5., -0.5, 0.], [20., 1., 20.]);
        shelf(&mut scene);
        block(&mut scene, "fence", [9., 0.5, -3.], [3., 1., 0.2]);
        let cliff = block(&mut scene, "cliff", [12.5, 4., -3.], [3., 8., 2.]);
        scene.world.insert(cliff, Climbable::default());
        let size = Vec3::new(1., 4., 1.);
        let lift = scene.add("lift", at(2.8, 2., 1.), Some(Body::kinematic()), Collider::cuboid(size));
        let ladder = scene.world.spawn("ladder");
        scene.world.with(ladder, at(0., -2., 0.55)).with(ladder, Ladder { size: Vec2::new(0.5, 4.) });
        scene.world.attach(ladder, Some(lift)).unwrap();
        let [x, y, z] = start;
        let hero = hero(&mut scene, x, y, z);
        for tick in 0..260 {
            walk(&mut scene, hero, if tick > 200 { way * -0.5 } else { way });
            scene.body(lift).velocity = Vec3::new(0., 0.1, 0.);
            scene.body(lift).spin = Vec3::new(0., 15., 0.);
            if tick == 22 {
                jump(&mut scene, hero);
            }
            swim(&mut scene, &water, 1);
            if tick % 9 != 0 || !modes.insert(format!("{:?}{x}", mode(&scene, hero))) {
                continue;
            }
            let (mut world, mut physics) = again(&scene);
            let (mut own, mut solver) = (scene.world.clone(), scene.physics.clone());
            for _ in 0..40 {
                let around = Surroundings { water: Some(&water), ..Default::default() };
                solver.step_in(&mut own, &around);
                physics.step_in(&mut world, &around);
                assert_eq!(state_hash(&world), state_hash(&own), "{modes:?}");
            }
        }
    }
    for mode in ["Dive", "Swim", "Hang", "PullUp", "Ladder", "Vault", "Wall"] {
        assert!(modes.iter().any(|seen| seen.starts_with(mode)), "{modes:?}");
    }
}

#[test]
fn what_is_gone_or_forbidden_holds_nobody() {
    for way in 0..3 {
        let mut scene = Scene::with_floor();
        let shelf = shelf(&mut scene);
        let hero = hero(&mut scene, 0., 0., -1.);
        hang(&mut scene, hero);
        match way {
            0 => drop(scene.world.remove::<Collider>(shelf)),
            1 => drop(scene.world.insert(shelf, Climbable { wall: true, ledge: false })),
            // The game takes it off, and its walk still goes there.
            _ => {
                walk(&mut scene, hero, AHEAD);
                scene.world.get_mut::<Agile>(hero).unwrap().mode = Mode::Free;
            }
        }
        scene.run(3);
        let agile = scene.world.get::<Agile>(hero).unwrap();
        assert_eq!((agile.mode, agile.on, agile.hold), (Mode::Free, None, Vec3::ZERO), "{way}");
        scene.run(60);
        near(scene.place(hero).y, 0., 0.03);
    }
    let mut scene = Scene::with_floor();
    let cliff = block(&mut scene, "cliff", [0., 5., -4.], [6., 10., 4.]);
    scene.world.insert(cliff, Climbable::default());
    let hero = hero(&mut scene, 0., 0., -1.);
    walk(&mut scene, hero, AHEAD);
    until(&mut scene, hero, Mode::Wall, 90);
    scene.run(60);
    scene.world.insert(cliff, Climbable { wall: false, ledge: true });
    scene.run(2);
    assert_eq!(mode(&scene, hero), Mode::Free);
}

#[test]
fn a_ladder_is_not_climbed_through_a_wall_and_needs_no_ledges() {
    let scene = |wall: Option<f32>| {
        let mut scene = Scene::with_floor();
        block(&mut scene, "roof", [0., 2., -4.], [6., 4., 4.]);
        if let Some(z) = wall {
            block(&mut scene, "pane", [0., 2.9, z], [6., 5.8, 0.04]);
        }
        let ladder = scene.add("ladder", at(0., 0., -1.95), None, Collider::cuboid(Vec3::new(0.5, 8., 0.05)));
        scene.world.insert(ladder, Ladder { size: Vec2::new(0.5, 4.) });
        let hero = hero(&mut scene, 0., 0., 0.);
        scene.world.get_mut::<Agile>(hero).unwrap().ledge = false;
        walk(&mut scene, hero, AHEAD);
        (scene, hero)
    };
    for z in [-1.8, -1.9] {
        let (mut behind, hero) = scene(Some(z));
        behind.run(120);
        assert_eq!(mode(&behind, hero), Mode::Free, "{z}");
        // And from above.
        *behind.world.get_mut(hero).unwrap() = at(0., 4., -3.);
        walk(&mut behind, hero, -AHEAD);
        for _ in 0..120 {
            behind.run(1);
            assert_eq!(mode(&behind, hero), Mode::Free, "{z}");
        }
    }
    let (mut free, hero) = scene(None);
    until(&mut free, hero, Mode::Ladder, 60);
    until(&mut free, hero, Mode::PullUp, 300);
    until(&mut free, hero, Mode::Free, 120);
    free.run(10);
    near(free.place(hero).y, 4., 0.03);
}

#[test]
fn who_pulls_itself_up_lets_go_of_what_is_forbidden_meanwhile() {
    let mut scene = Scene::with_floor();
    let shelf = shelf(&mut scene);
    let hero = hero(&mut scene, 0., 0., -1.);
    hang(&mut scene, hero);
    walk(&mut scene, hero, AHEAD);
    until(&mut scene, hero, Mode::PullUp, 60);
    scene.world.insert(shelf, Climbable { wall: false, ledge: false });
    scene.run(1);
    assert_eq!(mode(&scene, hero), Mode::Free);
}

#[test]
fn a_board_is_vaulted_and_held_like_everything_else() {
    for thick in [0.3, 0.05, 0.02] {
        for from in 0..12 {
            let mut scene = Scene::with_floor();
            block(&mut scene, "fence", [0., 0.5, -3. - thick * 0.5], [4., 1., thick]);
            let hero = hero(&mut scene, 0., 0., -1.7 - 0.01 * from as f32);
            walk(&mut scene, hero, AHEAD);
            scene.run(3);
            until_near(&mut scene, hero, -2.5);
            jump(&mut scene, hero);
            until(&mut scene, hero, Mode::Vault, 3);
            until(&mut scene, hero, Mode::Free, 60);
            assert!(scene.place(hero).z < -3.2, "{thick} {from}: {:?}", scene.place(hero));
        }
    }
}

#[test]
fn who_wades_climbs_a_wall() {
    let mut scene = Scene::new();
    block(&mut scene, "bed", [0., -0.6, 0.], [20., 1., 20.]);
    let cliff = block(&mut scene, "cliff", [0., 5., -4.], [6., 12., 4.]);
    scene.world.insert(cliff, Climbable::default());
    let hero = hero(&mut scene, 0., -0.1, -1.);
    let water = lake(-5., Vec3::ZERO);
    walk(&mut scene, hero, AHEAD);
    swim(&mut scene, &water, 90);
    assert_eq!(mode(&scene, hero), Mode::Wall);
}

#[test]
fn a_fence_that_is_gone_is_no_vault() {
    let mut scene = Scene::with_floor();
    let fence = block(&mut scene, "fence", [0., 0.5, -3.], [4., 1., 0.3]);
    let hero = hero(&mut scene, 0., 0., -1.9);
    walk(&mut scene, hero, AHEAD);
    scene.run(3);
    jump(&mut scene, hero);
    until(&mut scene, hero, Mode::Vault, 3);
    scene.world.remove::<Collider>(fence);
    scene.run(2);
    assert_eq!(mode(&scene, hero), Mode::Free);
    assert!(scene.place(hero).y < 0.3);
}

#[test]
fn a_current_lifts_as_fast_as_it_is_and_a_sheet_over_the_head_takes_the_breath() {
    let mut scene = Scene::new();
    let hero = hero(&mut scene, 0., -8., -3.);
    let water = lake(-20., Vec3::new(0., 1., 0.));
    scene.world.get_mut::<Agile>(hero).unwrap().mode = Mode::Dive;
    swim(&mut scene, &water, 1);
    near(scene.world.get::<Character>(hero).unwrap().velocity.y, 5. / 60., 1e-4);

    let mut scene = Scene::with_floor();
    let hero = self::hero(&mut scene, 0., 0., 0.);
    let sheet = |_: &World, at: Vec3| (1.4..=1.8).contains(&at.y).then_some(Pool { height: 1.8, flow: Vec3::ZERO });
    swim(&mut scene, &sheet, 5);
    let agile = scene.world.get::<Agile>(hero).unwrap();
    assert_eq!((agile.mode, agile.under), (Mode::Free, 5));
}

#[test]
fn it_climbs_as_fast_as_it_is_told() {
    let mut scene = Scene::with_floor();
    let ladder = scene.world.spawn("ladder");
    scene.world.with(ladder, at(0., 0., -2.)).with(ladder, Ladder { size: Vec2::new(0.5, 20.) });
    let hero = hero(&mut scene, 0., 0., -1.4);
    scene.world.get_mut::<Agile>(hero).unwrap().climb_speed = 4.;
    walk(&mut scene, hero, AHEAD);
    until(&mut scene, hero, Mode::Ladder, 60);
    scene.run(20);
    let before = scene.place(hero).y;
    scene.run(60);
    near(scene.place(hero).y - before, 4., 0.1);
}

#[test]
fn breath_counts_from_the_head_of_now() {
    let under = |crouch: Option<f32>, mirror: f32, depth: f32| {
        let mut scene = Scene::with_floor();
        let hero = hero(&mut scene, 0., 0., -3.);
        scene.world.get_mut::<Transform>(hero).unwrap().scale = Vec3::new(mirror, 1., 1.);
        scene.world.get_mut::<Character>(hero).unwrap().crouch = crouch;
        scene.world.get_mut::<Agile>(hero).unwrap().swim = false;
        let water = move |_: &World, at: Vec3| (at.y <= depth).then_some(Pool { height: depth, flow: Vec3::ZERO });
        swim(&mut scene, &water, 30);
        scene.world.get::<Agile>(hero).unwrap().under > 0
    };
    for mirror in [1., -1.] {
        assert!(!under(None, mirror, 1.));
        assert!(under(None, mirror, 1.79));
        assert!(under(Some(0.8), mirror, 1.));
        assert!(!under(Some(0.8), mirror, 0.6));
    }
}

#[test]
fn numbers_out_of_the_world_stay_numbers() {
    for huge in [1e30, f32::MAX, f32::NAN] {
        let mut scene = Scene::new();
        let hero = hero(&mut scene, 0., -3., -3.);
        let water = move |_: &World, _: Vec3| Some(Pool { height: 0., flow: Vec3::new(huge, 0., -huge) });
        let (agile, character) = (Agile { swim_speed: huge, ..Agile::default() }, Character::default());
        scene.world.insert(hero, agile);
        scene.world.insert(hero, Character { walk: Vec3::new(huge, huge, 0.), ..character });
        swim(&mut scene, &water, 30);
        let agile = scene.world.get::<Agile>(hero).unwrap();
        assert!(agile.gone.is_finite() && agile.depth.is_finite(), "{agile:?}");
        assert!(scene.place(hero).is_finite());

        let mut scene = Scene::with_floor();
        let ladder = scene.world.spawn("ladder");
        scene.world.with(ladder, at(0., 0., -1.)).with(ladder, Ladder::default());
        let hero = self::hero(&mut scene, 0., 0., -0.5);
        scene.world.get_mut::<Agile>(hero).unwrap().climb_speed = huge;
        walk(&mut scene, hero, AHEAD);
        until(&mut scene, hero, Mode::Ladder, 10);
        scene.run(20);
        assert!(scene.place(hero).is_finite());
    }
    let (physics, _) = load_with::<Physics>(b"{\"unit\": -1}", Reader::tolerant()).unwrap();
    assert_eq!(physics.unit, 1.);
    let small = load_with::<Physics>(&save(&Physics::with_unit(5e-4)), Reader::tolerant()).unwrap().0;
    assert_eq!(small.unit, 5e-4);
    let fault = load_with::<Physics>(b"{\"unit\": -1}", Reader::strict()).err().unwrap();
    assert!(fault.to_string().contains("out of range"), "{fault}");
}

#[test]
fn only_who_dived_grows_around_its_middle() {
    let mut scene = Scene::with_floor();
    let hero = hero(&mut scene, 0., 0., 0.);
    scene.world.remove::<Agile>(hero);
    scene.world.get_mut::<Character>(hero).unwrap().crouch = Some(0.8);
    scene.run(5);
    // Something else of the game puts the middle back, for a reason of its own.
    scene.world.get_mut::<Collider>(hero).unwrap().offset.y = 0.9;
    scene.run(1);
    near(scene.world.get::<Collider>(hero).unwrap().offset.y, 0.9, 0.);
}

#[test]
fn a_stride_is_for_who_walks_and_stops_where_it_holds_on() {
    let mut scene = Scene::with_floor();
    let ladder = scene.world.spawn("ladder");
    scene.world.with(ladder, at(0., 0., -2.)).with(ladder, Ladder::default());
    let hero = hero(&mut scene, 0., 0., 0.);
    walk(&mut scene, hero, AHEAD);
    scene.run(5);
    let (mut query, mut stride) =
        (scene.physics.walking(&scene.world, hero).unwrap(), scene.physics.stride(&scene.world, hero).unwrap());
    while let Ok(real) = scene.physics.stride(&scene.world, hero) {
        assert_eq!(stride, real);
        query.advance(&mut stride).unwrap();
        scene.run(1);
    }
    assert_eq!(mode(&scene, hero), Mode::Ladder);
    query.renew(&scene.world).unwrap();
    (0..30).for_each(|_| query.advance(&mut stride).unwrap());
    assert!(stride.place.position.z < -2., "it walks on: {:?}", stride.place);
}

/// Somebody who wants something else all the time, among crooked rocks, ladders, a lift and water.
#[test]
fn whatever_it_wants_it_neither_jumps_about_nor_gets_into_anything() {
    let mut modes = std::collections::BTreeMap::new();
    for seed in 0..40u64 {
        let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut roll = |low: f32, high: f32| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            low + (high - low) * ((dice >> 40) as f32 / (1u64 << 24) as f32)
        };
        let mut scene = Scene::new();
        block(&mut scene, "bed", [0., -4.5, 0.], [40., 1., 40.]);
        block(&mut scene, "ground", [0., -2.45, 10.], [40., 5., 20.]);
        let mut solid = Vec::new();
        for _ in 0..14 {
            let tilt = Quat::from_axis_angle(Vec3::RIGHT, f64::from(roll(-0.3, 0.3)));
            let turn = Quat::from_axis_angle(Vec3::UP, f64::from(roll(0., 6.)));
            let place = Transform { rotation: turn * tilt, ..at(roll(-7., 7.), roll(-1., 3.), roll(-7., 7.)) };
            let size = Vec3::new(roll(0.4, 5.), roll(0.4, 5.), roll(0.2, 4.));
            let rock = scene.add("rock", place, None, Collider::cuboid(size));
            scene.world.insert(rock, Climbable { wall: roll(0., 1.) > 0.3, ledge: true });
            solid.push((place, size));
        }
        let lift = scene.add("lift", at(0., 1., 0.), Some(Body::kinematic()), Collider::cuboid(Vec3::new(2., 4., 2.)));
        let ladder = scene.world.spawn("ladder");
        scene.world.with(ladder, at(0., -2., 1.)).with(ladder, Ladder { size: Vec2::new(0.5, 4.) });
        scene.world.attach(ladder, Some(lift)).unwrap();
        let hero = hero(&mut scene, roll(-6., 6.), 6., roll(-6., 6.));
        let water = lake(-4., Vec3::new(0.3, 0., 0.));
        let mut way = Vec3::ZERO;
        for tick in 0..900 {
            if tick % 40 == 0 {
                way = Vec3::new(roll(-4., 4.), if roll(0., 1.) > 0.7 { roll(-3., 3.) } else { 0. }, roll(-4., 4.));
                scene.body(lift).velocity = Vec3::new(0., if tick % 480 < 240 { 0.4 } else { -0.4 }, 0.);
                scene.body(lift).spin = Vec3::new(0., 20., 0.);
            }
            walk(&mut scene, hero, way);
            if roll(0., 1.) < 0.03 {
                jump(&mut scene, hero);
            }
            scene.world.get_mut::<Character>(hero).unwrap().drop = roll(0., 1.) < 0.002;
            let before = scene.place(hero);
            swim(&mut scene, &water, 1);
            let (place, now) = (scene.place(hero), mode(&scene, hero));
            *modes.entry(format!("{now:?}")).or_insert(0) += 1;
            let character = scene.world.get::<Character>(hero).unwrap();
            assert!(place.is_finite() && character.velocity.is_finite());
            let far = before.distance_to(place);
            let most = character.velocity.length().max(6.) / 60. + 0.15;
            // Out of the low shape of a diver its origin goes up with it.
            let grows = scene.world.get::<Agile>(hero).unwrap().ticks < 3;
            assert!(far < if grows { 0.9 } else { most }, "seed {seed} tick {tick} {now:?}: {far}");
            if now != Mode::Dive && character.tall.is_none() {
                for (rock, size) in &solid {
                    let middle = rock.matrix().affine_inverse() * (place + Vec3::UP * 0.9);
                    let deep = (size.x / 2. - middle.x.abs())
                        .min(size.y / 2. - middle.y.abs())
                        .min(size.z / 2. - middle.z.abs());
                    assert!(deep < 0., "seed {seed} tick {tick} {now:?}: in a rock by {deep}");
                }
            }
        }
    }
    for mode in ["Free", "Swim", "Dive", "Ladder", "Wall", "Hang", "PullUp"] {
        assert!(modes.contains_key(mode), "{modes:?}");
    }
}
