//! Random scenes: the same after every step on one thread and with a number of threads that is another in each step,
//! also in a clone and after a save.
use super::*;
use agentengine_core::jobs::{attempt, each_of_team};
use agentengine_reflect::{Reader, Reflect, load_with, save};
use agentengine_world::{Entity, Random, Types};
use std::cell::RefCell;

const STEPS: usize = 60;

/// What the two dimensions have in common here.
trait Scene: Clone + Reflect {
    fn threads(&mut self, threads: Threads);
    fn step(&mut self);
    /// The physics and the world.
    fn hashes(&self) -> [u64; 2];
    fn types() -> Types;
}

/// Allows the program's own team at random, and counts the steps that had it.
struct Now {
    random: RefCell<Random>,
    shared: Cell<usize>,
}
impl Chooser for Now {
    fn begins(&self, _: usize) -> bool {
        self.random.borrow_mut().chance(0.7)
    }
    fn ended(&self, shared: bool) {
        self.shared.set(self.shared.get() + usize::from(shared));
    }
}

/// Changes the scene before a step.
type Act<S> = fn(&mut S, &mut Random, usize);

#[derive(Debug, PartialEq)]
enum End {
    Same,
    /// Both sides have panicked in this step. What it leaves is half done, and the same only by chance: a step on
    /// several threads has begun more of it. So nothing is compared after it.
    Panicked(usize),
}

/// Also how many large steps the program's own team has shared. `None` in [`teams`] leaves that to a [`Chooser`].
fn compare<S: Scene>(seed: u64, steps: usize, scene: fn(&mut Random) -> S, act: Act<S>) -> (End, usize) {
    let teams = teams();
    let mut random = Random::new(seed);
    let mut one = scene(&mut random);
    one.threads(Some(&Arc::new(Team::new(1))));
    let mut other = one.clone();
    let mut choose = random.fork("threads");
    let now = Rc::new(Now { random: RefCell::new(random.fork("now")), shared: Cell::new(0) });
    for step in 0..steps {
        let mut same = random.clone();
        act(&mut one, &mut random, step);
        act(&mut other, &mut same, step);
        match choose.whole(0, 15) {
            0 => other = other.clone(),
            1 => {
                let reader = Reader::tolerant().give(Arc::new(S::types()));
                let (loaded, notes) = load_with::<S>(&save(&other), reader).unwrap();
                assert_eq!(notes, [""; 0]);
                other = loaded;
            }
            _ => {}
        }
        let team = if choose.chance(0.5) { None } else { choose.pick(&teams).unwrap().as_ref() };
        other.threads(team);
        let panics = [&mut one, &mut other].map(|side| attempt(|| choosing(now.clone(), || side.step())).is_none());
        let threads = team.map(|team| team.threads());
        assert_eq!(panics[0], panics[1], "seed {seed}, step {step}, {threads:?} threads: only one side panics");
        if panics[0] {
            return (End::Panicked(step), now.shared.get());
        }
        assert_eq!(one.hashes(), other.hashes(), "seed {seed}, step {step}, {threads:?} threads: another state");
    }
    (End::Same, now.shared.get())
}

/// No ordinary scene may panic, because nothing would be compared after that.
/// Gives how many steps the program's own team has shared.
fn all_the_same<S: Scene>(
    seeds: std::ops::Range<u64>,
    steps: usize,
    scene: fn(&mut Random) -> S,
    act: Act<S>,
) -> usize {
    let all: Vec<_> = seeds.map(|seed| (seed, compare(seed, steps, scene, act))).collect();
    let skipped: Vec<_> = all.iter().filter(|(_, (end, _))| *end != End::Same).collect();
    assert!(skipped.is_empty(), "these scenes were not compared to the end: {skipped:?}");
    all.iter().map(|(_, (_, shared))| shared).sum()
}

/// Small scenes have no large steps. Those of a crowd must have had the program's own team, or it was never tried.
fn was_shared(steps: usize) {
    // A computer with few processors has no team.
    let has_team = cfg!(feature = "threads") && !each_of_team(|| ()).is_empty();
    assert!(steps > 10 || !has_team, "only {steps} steps had the program's own team");
}

#[cfg(feature = "space")]
mod space {
    use super::*;
    use agentengine_core::{Quat, Vec3};
    use agentengine_physics::{Body, BodyKind, Character, Collider, Joint, JointKind, Motor, Physics, Shape, types};
    use agentengine_world::Transform;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[derive(Clone, Reflect)]
    pub struct Space {
        pub world: World,
        pub physics: Physics,
        pub all: Vec<Entity>,
    }

    impl Scene for Space {
        fn threads(&mut self, threads: Threads) {
            self.physics.step_with(threads);
        }
        fn step(&mut self) {
            self.physics.step(&mut self.world);
        }
        fn hashes(&self) -> [u64; 2] {
            [state_hash(&self.physics), state_hash(&self.world)]
        }
        fn types() -> Types {
            let mut all = Types::new();
            types(all.add::<Transform>());
            all
        }
    }

    fn number(random: &mut Random, low: f64, high: f64) -> f32 {
        random.range(low, high) as f32
    }
    fn near(random: &mut Random, far: f64) -> Vec3 {
        Vec3::new(number(random, -far, far), number(random, -far, far), number(random, -far, far))
    }
    fn shape(random: &mut Random) -> Shape {
        let size = number(random, 0.3, 1.1);
        match random.whole(0, 5) {
            0 => Shape::Ball { radius: size / 2. },
            1 => Shape::Capsule { radius: size / 3., height: size * 1.5 },
            2 => Shape::Cylinder { radius: size / 2., height: size },
            3 => Shape::Hull { points: (0..10).map(|_| near(random, 0.6)).collect() },
            _ => Shape::Box { size: Vec3::new(size, number(random, 0.3, 1.1), number(random, 0.3, 1.1)) },
        }
    }
    fn joint(random: &mut Random, to: Entity) -> Joint {
        let kind = match random.whole(0, 5) {
            0 => JointKind::Fixed,
            1 => JointKind::Hinge { axis: Vec3::UP, limits: Some([-30., 40.]), motor: Some(Motor::speed(90.)) },
            2 => JointKind::Spring { length: None, stiffness: 50., damping: 1. },
            3 => JointKind::Limb {
                middle: Quat::IDENTITY,
                axis: Vec3::UP,
                swing: 45.,
                twist: [-20., 30.],
                aim: Quat::IDENTITY,
                tone: [20., 2.],
            },
            _ => JointKind::Ball,
        };
        let mut joint = Joint::new(kind, to).at(near(random, 0.5));
        joint.collide = random.chance(0.5);
        joint.strength = random.chance(0.2).then(|| number(random, 50., 3000.));
        joint
    }

    /// Bodies of all kinds in a heap over uneven or flat ground.
    fn heap(random: &mut Random) -> Space {
        heap_of(random, None)
    }
    fn heap_of(random: &mut Random, count: Option<i64>) -> Space {
        let (mut world, mut all) = (World::new(), Vec::new());
        let ground = world.spawn("ground");
        let uneven = Shape::Heights {
            size: agentengine_core::Vec2::new(40., 40.),
            columns: 30,
            heights: (0..900).map(|_| number(random, 0., 0.6)).collect(),
        };
        let flat = Shape::Box { size: Vec3::new(40., 1., 40.) };
        world.with(ground, Transform::at(Vec3::DOWN * 0.5));
        world.with(ground, Collider::from(if random.chance(0.5) { uneven } else { flat }));
        let walker = world.spawn("walker");
        world.with(walker, Transform::at(Vec3::new(-6., 3., 0.)));
        world.with(walker, Character { walk: Vec3::RIGHT * 3., ..Character::default() });
        let (joints, fast) = (random.unit() * 0.5, random.unit() * 0.6);
        let usual = random.whole(90, 260);
        for i in 0..count.unwrap_or(usual) {
            let place = Vec3::new((i % 6) as f32 - 3., (i / 36) as f32 + 1.2, (i / 6 % 6) as f32 - 3.);
            let one = world.spawn("");
            world.with(one, Transform::at(place * random.range(0.9, 1.3) + near(random, 0.1)));
            let mut collider = Collider::from(shape(random));
            collider.sensor = random.chance(0.05);
            collider.restitution = number(random, 0., 0.6);
            world.with(one, collider);
            let mut body = Body { mass: number(random, 0.5, 20.), can_sleep: random.chance(0.8), ..Body::dynamic() };
            if random.chance(fast) {
                body.velocity = near(random, 40.);
                body.continuous = random.chance(0.3);
            }
            if random.chance(0.1) {
                body.iterations = 3;
            }
            world.with(one, body);
            if let Some(last) = all.last().filter(|_| random.chance(joints)) {
                world.insert(one, joint(random, *last));
            }
            all.push(one);
        }
        Space { world, physics: Physics::new(), all }
    }

    fn act(scene: &mut Space, random: &mut Random, _step: usize) {
        let Space { world, physics, all } = scene;
        for _ in 0..random.whole(0, 3) {
            let one = *random.pick(all).unwrap();
            let (what, many) = (random.whole(0, 9), near(random, 20.));
            if !world.contains(one) {
                continue;
            }
            match what {
                0 => physics.hit(one, many),
                1 => physics.explode(many * 0.2, 6., 30.),
                2 => _ = world.despawn(one),
                3 => physics.sleep(world, one),
                4 => drop(world.remove::<Joint>(one)),
                5 => world.get_mut::<Body>(one).unwrap().velocity = many,
                6 => world.get_mut::<Transform>(one).unwrap().position = many * 0.3 + Vec3::UP * 7.,
                7 => world.get_mut::<Collider>(one).unwrap().shape = shape(random),
                8 => world.get_mut::<Collider>(one).unwrap().sensor ^= true,
                _ => world.get_mut::<Body>(one).unwrap().kind = kind(random),
            }
        }
    }
    fn kind(random: &mut Random) -> BodyKind {
        *random.pick(&[BodyKind::Dynamic, BodyKind::Fixed, BodyKind::Kinematic]).unwrap()
    }

    #[test]
    fn random_scenes_in_space_are_the_same_with_any_number_of_threads() {
        all_the_same(1..25, STEPS, heap, act);
    }

    /// Now and then many come to one point, among fixed ones that are there already, and some things change as always.
    fn gather(scene: &mut Space, random: &mut Random, step: usize) {
        act(scene, random, step);
        if step % 8 == 1 {
            let place = near(random, 4.) + Vec3::UP * 6.;
            let spread = random.unit() * 0.6;
            for number in 0..70 {
                let one = *random.pick(&scene.all).unwrap();
                if !scene.world.contains(one) {
                    continue;
                }
                scene.world.get_mut::<Transform>(one).unwrap().position = place + near(random, spread);
                if number < 25 {
                    scene.world.get_mut::<Collider>(one).unwrap().shape = Shape::Box { size: Vec3::ONE };
                    scene.world.get_mut::<Body>(one).unwrap().kind = kind(random);
                }
            }
        }
    }

    #[test]
    fn those_who_come_to_one_place_in_space_are_the_same_with_any_number_of_threads() {
        let limited = |random: &mut Random| {
            let mut scene = heap(random);
            scene.physics.crowd_limit = 24;
            scene
        };
        all_the_same(1..13, STEPS, limited, gather);
        let mut scene = limited(&mut Random::new(1));
        let mut most = 0;
        for step in 0..20 {
            gather(&mut scene, &mut Random::new(step as u64), step);
            scene.step();
            most = most.max(scene.physics.crowded());
        }
        assert!(most > 20, "only {most} were crowded");
    }

    /// Small stacks that come to rest and fall asleep, many in the same step. Rapier collects them from several threads.
    fn stacks(random: &mut Random) -> Space {
        let (mut world, mut all) = (World::new(), Vec::new());
        let ground = world.spawn("ground");
        world.with(ground, Transform::at(Vec3::DOWN * 0.5));
        world.with(ground, Collider::cuboid(Vec3::new(90., 1., 90.)));
        for i in 0..1400 {
            let place = Vec3::new((i / 4 % 20) as f32 * 2., (i % 4) as f32 + 0.5, (i / 80) as f32 * 2.);
            let one = world.spawn("");
            world.with(one, Transform::at(place - Vec3::new(20., 0., 18.)));
            let velocity = if random.chance(0.1) { near(random, 1.) } else { Vec3::ZERO };
            world.with(one, Collider::cuboid(Vec3::ONE)).with(one, Body { velocity, ..Body::dynamic() });
            all.push(one);
        }
        Space { world, physics: Physics::new(), all }
    }

    #[test]
    fn a_crowd_that_falls_asleep_is_the_same_with_any_number_of_threads() {
        was_shared(all_the_same(1..3, STEPS, stacks, act));
    }

    /// Rapier shares out its work in pieces of up to 1,024 bodies, pairs or joints, and small scenes fill only one. These
    /// seeds have found the most mistakes that were put into it for a trial.
    #[test]
    fn a_crowd_in_space_is_the_same_with_any_number_of_threads() {
        let some = all_the_same(6..8, STEPS, |random| heap_of(random, Some(1400)), act);
        let many = all_the_same(2..3, 20, |random| heap_of(random, Some(5200)), act);
        was_shared(some + many);
    }

    /// Rapier puts what changes its kind into its tree again. Beside it lifts jump, which changes the tree too.
    #[test]
    fn bodies_in_space_may_change_their_kind_while_the_threads_change() {
        let act: Act<Space> = |scene, random, step| {
            for number in 0..12 {
                let one = scene.all[(step * 12 + number * 7) % scene.all.len()];
                scene.world.get_mut::<Body>(one).unwrap().kind = kind(random);
                if number < 4 {
                    scene.world.get_mut::<Transform>(one).unwrap().position += Vec3::UP * random.range(3., 9.);
                }
            }
        };
        all_the_same(1..9, STEPS, heap, act);
    }

    /// What is left of a random scene with 2,600 bodies: a sensor stretched to 3,000 kilometres beside a hull. Parry 0.31.1
    /// divides by nothing when it asks whether they touch, and says so with a panic.
    fn stretched(_: &mut Random) -> Space {
        let mut world = World::new();
        let sensor = world.spawn("sensor");
        let place = Transform {
            position: Vec3::new(-19.642853, 25.703497, 15.0197315),
            rotation: Quat { x: -0.32154024, y: 0.3742558, z: -0.2809139, w: -0.82318395 },
            scale: Vec3::new(3_000_000., 1., 1.),
        };
        let cylinder = Shape::Cylinder { radius: 0.52949005, height: 1.0589801 };
        world.with(sensor, place);
        world.with(sensor, Collider { sensor: true, ..Collider::from(cylinder) });
        let hull = world.spawn("hull");
        let place = Transform {
            position: Vec3::new(-16.007692, 29.3199, -9.317248),
            rotation: Quat { x: -0.10041765, y: -0.022164192, z: 0.59666383, w: -0.79587525 },
            scale: Vec3::ONE,
        };
        let points = vec![
            Vec3::new(0.10509789, 0.061032653, -0.28204033),
            Vec3::new(-0.13478006, -0.261806, -0.1730042),
            Vec3::new(-0.3148948, 0.27849045, 0.020679206),
            Vec3::new(0.030742139, -0.11438684, 0.36109874),
        ];
        world.with(hull, place).with(hull, Body::dynamic());
        world.with(hull, Collider::from(Shape::Hull { points }));
        Space { world, physics: Physics::new(), all: vec![sensor, hull] }
    }

    #[test]
    fn a_step_panics_with_any_number_of_threads_or_with_none() {
        assert_eq!(compare(1, STEPS, stretched, |_, _, _| ()).0, End::Panicked(0));
        let panic = |team: Threads| {
            let mut scene = stretched(&mut Random::new(1));
            scene.threads(team);
            let panic = catch_unwind(AssertUnwindSafe(|| scene.step())).unwrap_err();
            // The threads are free for the next step.
            let mut next = heap(&mut Random::new(1));
            next.threads(team);
            next.step();
            (*panic.downcast_ref::<&str>().unwrap(), next.hashes())
        };
        let all: Vec<_> = teams().iter().map(|team| panic(team.as_ref())).collect();
        assert!(all.iter().all(|one| *one == all[0]), "{all:?}");
        assert!(all[0].0.contains("denom != 0.0"), "{all:?}");
    }

    /// Without what made it panic the game goes on, and so does its save.
    #[test]
    fn a_shape_that_changed_before_a_panic_is_not_forgotten() {
        let Space { mut world, mut physics, all } = stretched(&mut Random::new(1));
        let bad: Vec<_> = all.iter().map(|it| world.remove::<Collider>(*it).unwrap()).collect();
        let falls = world.remove::<Body>(all[1]).unwrap();
        let floor = world.spawn("floor");
        world.with(floor, Transform::at(Vec3::new(0., -0.5, 0.)));
        world.with(floor, Collider::cuboid(Vec3::new(40., 1., 40.)).one_way());
        let hull = |high: f32| {
            let corner =
                |i: u32| Vec3::new((i & 1) as f32 - 0.5, ((i >> 1 & 1) as f32 - 0.5) * high, (i >> 2) as f32 - 0.5);
            Collider { friction: 0., ..Collider::hull((0..8).map(corner).collect()) }
        };
        let it = world.spawn("crate");
        let slow = Body { velocity: Vec3::new(0.01, 0., 0.), can_sleep: false, ..Body::dynamic() };
        world.with(it, Transform::at(Vec3::new(0., 0.5, 0.))).with(it, slow).with(it, hull(1.));
        (0..33).for_each(|_| physics.step(&mut world));
        world.with(it, hull(0.5)).with(all[1], falls);
        all.iter().zip(bad).for_each(|(it, bad)| drop(world.insert(*it, bad)));
        catch_unwind(AssertUnwindSafe(|| physics.step(&mut world))).unwrap_err();
        all.iter().for_each(|it| assert!(world.despawn(*it)));
        let (mut loaded, _) = agentengine_reflect::load::<Physics>(&agentengine_reflect::save(&physics)).unwrap();
        let mut other = world.clone();
        for step in 0..60 {
            physics.step(&mut world);
            loaded.step(&mut other);
            assert_eq!(state_hash(&physics), state_hash(&loaded), "{step}");
            // It falls at once, not only when it has moved on.
            let fallen = 0.5 - world.get::<Transform>(it).unwrap().position.y;
            assert!(step < 5 || fallen > 0.02, "{step}: {fallen}");
        }
        assert!((world.get::<Transform>(it).unwrap().position.y - 0.25).abs() < 0.01);
    }
}

#[cfg(feature = "flat")]
mod flat {
    use super::*;
    use agentengine_core::Vec2;
    use agentengine_physics::{Body2, BodyKind, Collider2, Joint2, JointKind2, Motor, Physics2, Shape2, types};
    use agentengine_world::Transform2;

    #[derive(Clone, Reflect)]
    pub struct Flat {
        pub world: World,
        pub physics: Physics2,
        pub all: Vec<Entity>,
    }

    impl Scene for Flat {
        fn threads(&mut self, threads: Threads) {
            self.physics.step_with(threads);
        }
        fn step(&mut self) {
            self.physics.step(&mut self.world);
        }
        fn hashes(&self) -> [u64; 2] {
            [state_hash(&self.physics), state_hash(&self.world)]
        }
        fn types() -> Types {
            let mut all = Types::new();
            types(all.add::<Transform2>());
            all
        }
    }

    fn number(random: &mut Random, low: f64, high: f64) -> f32 {
        random.range(low, high) as f32
    }
    fn near(random: &mut Random, far: f64) -> Vec2 {
        Vec2::new(number(random, -far, far), number(random, -far, far))
    }
    fn shape(random: &mut Random) -> Shape2 {
        let size = number(random, 0.3, 1.1);
        match random.whole(0, 4) {
            0 => Shape2::Ball { radius: size / 2. },
            1 => Shape2::Capsule { radius: size / 3., height: size * 1.5 },
            2 => Shape2::Hull { points: (0..8).map(|_| near(random, 0.6)).collect() },
            _ => Shape2::Box { size: Vec2::new(size, number(random, 0.3, 1.1)) },
        }
    }

    fn wall(random: &mut Random) -> Flat {
        wall_of(random, None)
    }
    fn wall_of(random: &mut Random, count: Option<i64>) -> Flat {
        let (mut world, mut all) = (World::new(), Vec::new());
        let ground = world.spawn("ground");
        let uneven = Shape2::Heights { width: 80., heights: (0..200).map(|_| number(random, 0., 0.6)).collect() };
        let flat = Shape2::Box { size: Vec2::new(80., 1.) };
        world.with(ground, Transform2::at(Vec2::new(0., -0.5)));
        world.with(ground, Collider2::from(if random.chance(0.5) { uneven } else { flat }));
        let (joints, fast) = (random.unit() * 0.5, random.unit() * 0.6);
        let usual = random.whole(120, 400);
        for i in 0..count.unwrap_or(usual) {
            let place = Vec2::new((i % 25) as f32 - 12., (i / 25) as f32 + 1.2);
            let one = world.spawn("");
            world.with(one, Transform2::at(place * random.range(0.9, 1.3) + near(random, 0.1)));
            let mut collider = Collider2::from(shape(random));
            collider.sensor = random.chance(0.05);
            collider.restitution = number(random, 0., 0.6);
            world.with(one, collider);
            let mut body = Body2 { mass: number(random, 0.5, 20.), can_sleep: random.chance(0.8), ..Body2::dynamic() };
            if random.chance(fast) {
                body.velocity = near(random, 40.);
                body.continuous = random.chance(0.3);
            }
            world.with(one, body);
            if let Some(last) = all.last().filter(|_| random.chance(joints)) {
                let kind = match random.whole(0, 3) {
                    0 => JointKind2::Fixed,
                    1 => JointKind2::Spring { length: None, stiffness: 50., damping: 1. },
                    _ => JointKind2::Hinge { limits: Some([-30., 40.]), motor: Some(Motor::speed(90.)) },
                };
                let mut joint = Joint2::new(kind, *last);
                joint.collide = random.chance(0.5);
                joint.strength = random.chance(0.2).then(|| number(random, 50., 3000.));
                world.insert(one, joint);
            }
            all.push(one);
        }
        Flat { world, physics: Physics2::new(), all }
    }

    fn act(scene: &mut Flat, random: &mut Random, _step: usize) {
        let Flat { world, physics, all } = scene;
        for _ in 0..random.whole(0, 3) {
            let one = *random.pick(all).unwrap();
            let (what, many) = (random.whole(0, 9), near(random, 20.));
            if !world.contains(one) {
                continue;
            }
            match what {
                0 => physics.hit(one, many),
                1 => physics.explode(many * 0.2, 6., 30.),
                2 => _ = world.despawn(one),
                3 => physics.sleep(world, one),
                4 => drop(world.remove::<Joint2>(one)),
                5 => world.get_mut::<Body2>(one).unwrap().velocity = many,
                6 => world.get_mut::<Transform2>(one).unwrap().position = many * 0.3 + Vec2::new(0., 9.),
                7 => world.get_mut::<Collider2>(one).unwrap().shape = shape(random),
                8 => world.get_mut::<Collider2>(one).unwrap().sensor ^= true,
                _ => world.get_mut::<Body2>(one).unwrap().kind = kind(random),
            }
        }
    }
    fn kind(random: &mut Random) -> BodyKind {
        *random.pick(&[BodyKind::Dynamic, BodyKind::Fixed, BodyKind::Kinematic]).unwrap()
    }

    #[test]
    fn random_scenes_in_the_plane_are_the_same_with_any_number_of_threads() {
        all_the_same(1..25, STEPS, wall, act);
    }

    /// Now and then many come to one point.
    fn gather(scene: &mut Flat, random: &mut Random, step: usize) {
        act(scene, random, step);
        if step % 8 == 1 {
            let place = near(random, 4.) + Vec2::new(0., 6.);
            let spread = random.unit() * 0.6;
            for number in 0..70 {
                let one = *random.pick(&scene.all).unwrap();
                if scene.world.contains(one) {
                    scene.world.get_mut::<Transform2>(one).unwrap().position = place + near(random, spread);
                    if number < 25 {
                        scene.world.get_mut::<Collider2>(one).unwrap().shape = Shape2::Box { size: Vec2::new(1., 1.) };
                        scene.world.get_mut::<Body2>(one).unwrap().kind = kind(random);
                    }
                }
            }
        }
    }

    #[test]
    fn those_who_come_to_one_place_in_the_plane_are_the_same_with_any_number_of_threads() {
        let limited = |random: &mut Random| {
            let mut scene = wall(random);
            scene.physics.crowd_limit = 24;
            scene
        };
        all_the_same(1..13, STEPS, limited, gather);
        let mut scene = limited(&mut Random::new(1));
        let mut most = 0;
        for step in 0..20 {
            gather(&mut scene, &mut Random::new(step as u64), step);
            scene.step();
            most = most.max(scene.physics.crowded());
        }
        assert!(most > 20, "only {most} were crowded");
    }

    #[test]
    fn a_crowd_in_the_plane_is_the_same_with_any_number_of_threads() {
        was_shared(all_the_same(1..3, STEPS, |random| wall_of(random, Some(1400)), act));
    }

    #[test]
    fn bodies_in_the_plane_may_change_their_kind_while_the_threads_change() {
        let act: Act<Flat> = |scene, random, step| {
            for number in 0..12 {
                let one = scene.all[(step * 12 + number * 7) % scene.all.len()];
                scene.world.get_mut::<Body2>(one).unwrap().kind = kind(random);
                if number < 4 {
                    scene.world.get_mut::<Transform2>(one).unwrap().position +=
                        Vec2::new(0., random.range(3., 9.) as f32);
                }
            }
        };
        all_the_same(1..9, STEPS, wall, act);
    }
}
