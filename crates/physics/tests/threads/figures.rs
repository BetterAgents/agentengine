//! Figures of limbs that fall through a one-way platform onto a heap: all that decides a step at once.
use super::*;
use agentengine_core::{Quat, Vec3};
use agentengine_physics::{Body, Collider, Event, Joint, JointKind, Physics, types};
use agentengine_reflect::{Reader, Reflect, load_with, save};
use agentengine_world::{Entity, Transform, Types};

const FIGURES: usize = 20;
const STEPS: usize = 150;
/// Where the platform is, far enough up for the figures to be fast there.
const PLATFORM: f32 = 6.;
/// Some limbs are put to sleep in these steps: on their way through the platform, and in the heap.
const SLEEPY: [usize; 3] = [38, 70, 110];

#[derive(Clone, Reflect)]
struct Fall {
    world: World,
    physics: Physics,
    /// The limbs of one figure after those of another.
    limbs: Vec<Entity>,
}

/// The place of a limb in its figure, half its length, its radius, the limb that holds it and where.
const LIMBS: [([f32; 2], f32, f32, usize, [f32; 2]); 11] = [
    ([0., 0.], 0.1, 0.13, 0, [0., 0.]),
    ([0., 0.4], 0.15, 0.14, 0, [0., 0.18]),
    ([0., 0.8], 0.05, 0.11, 1, [0., 0.65]),
    ([-0.24, 0.35], 0.13, 0.05, 1, [-0.24, 0.53]),
    ([-0.24, 0.0], 0.12, 0.04, 3, [-0.24, 0.17]),
    ([0.24, 0.35], 0.13, 0.05, 1, [0.24, 0.53]),
    ([0.24, 0.0], 0.12, 0.04, 5, [0.24, 0.17]),
    ([-0.1, -0.42], 0.2, 0.07, 0, [-0.1, -0.17]),
    ([-0.1, -0.88], 0.2, 0.05, 7, [-0.1, -0.65]),
    ([0.1, -0.42], 0.2, 0.07, 0, [0.1, -0.17]),
    ([0.1, -0.88], 0.2, 0.05, 9, [0.1, -0.65]),
];

impl Fall {
    fn new() -> Self {
        let (mut world, physics) = (World::new(), Physics::new());
        let mut scenery = |name, place, collider: Collider| {
            let entity = world.spawn(name);
            world.with(entity, place).with(entity, collider);
        };
        scenery("ground", Transform::at(Vec3::new(0., -0.5, 0.)), Collider::cuboid(Vec3::new(40., 1., 40.)));
        // Its solid side is below, so what falls passes through it.
        let over = Quat::from_axis_angle(Vec3::RIGHT, std::f64::consts::PI);
        let place = Transform { rotation: over, ..Transform::at(Vec3::new(0., PLATFORM, 0.)) };
        scenery("platform", place, Collider::cuboid(Vec3::new(12., 0.1, 12.)).one_way());
        for i in 0..108 {
            let (x, y, z) = ((i % 6) as f32, (i / 36) as f32, (i / 6 % 6) as f32);
            let one = world.spawn("brick");
            let place = Vec3::new(x * 0.62 - 1.5 + y * 0.05, 0.3 + y * 0.61, z * 0.62 - 1.5);
            world.with(one, Transform::at(place)).with(one, Collider::cuboid(Vec3::splat(0.6)));
            world.with(one, Body { mass: 8., ..Body::dynamic() });
        }
        let mut limbs = Vec::new();
        for figure in 0..FIGURES {
            let (x, z) = ((figure % 5) as f32 * 0.8 - 1.6, (figure / 5) as f32 * 0.8 - 1.2);
            let turn = Quat::from_euler(Vec3::new(figure as f32 * 0.4, figure as f32 * 0.9, 0.3));
            let middle = Vec3::new(x, PLATFORM + 4. + (figure % 3) as f32 * 1.4, z);
            let flat = |[x, y]: [f32; 2]| Vec3::new(x, y, 0.);
            let first = limbs.len();
            for (i, (place, half, radius, parent, joint)) in LIMBS.into_iter().enumerate() {
                let limb = world.spawn("limb");
                let transform = Transform { rotation: turn, ..Transform::at(middle + turn * flat(place)) };
                let body = Body {
                    mass: 2. + 60. * radius,
                    velocity: Vec3::new(0., -6., 0.),
                    iterations: if figure % 4 == 1 { 3 } else { 0 },
                    group: limbs.get(first).copied(),
                    ..Body::dynamic()
                };
                world.with(limb, transform).with(limb, Collider::capsule(radius, 2. * (half + radius)));
                world.with(limb, body);
                if i > 0 {
                    let kind = JointKind::Limb {
                        middle: Quat::IDENTITY,
                        axis: Vec3::UP,
                        swing: 50.,
                        twist: [-20., 20.],
                        aim: Quat::IDENTITY,
                        tone: if figure % 2 == 0 { [20., 2.] } else { [0., 0.] },
                    };
                    let mut joint = Joint::new(kind, limbs[first + parent]).at(flat(joint) - flat(place));
                    // It holds in the air and breaks on the ground.
                    joint.strength = (figure == 7 && i == 7).then_some(300.);
                    world.insert(limb, joint);
                }
                limbs.push(limb);
            }
        }
        Self { world, physics, limbs }
    }

    fn step(&mut self, number: usize) {
        if SLEEPY.contains(&number) {
            // Two limbs of every third figure, while their neighbours stay awake.
            for figure in self.limbs.chunks(LIMBS.len()).step_by(3) {
                for limb in [figure[1], figure[8]] {
                    self.physics.sleep(&mut self.world, limb);
                }
            }
        }
        self.physics.step(&mut self.world);
    }

    /// Everything, and not only the places.
    fn hashes(&self) -> [u64; 2] {
        [state_hash(&self.physics), state_hash(&self.world)]
    }

    fn again(&self) -> Self {
        let mut all = Types::new();
        types(all.add::<Transform>());
        let (fall, notes) = load_with::<Self>(&save(self), Reader::tolerant().give(Arc::new(all))).unwrap();
        assert_eq!(notes, [""; 0]);
        fall
    }
}

/// The state after every step. `change` may put another state or other threads in place before a step.
fn run(threads: Threads, mut change: impl FnMut(usize, &mut Fall)) -> Vec<[u64; 2]> {
    let mut fall = Fall::new();
    fall.physics.step_with(threads);
    let step = |number| {
        change(number, &mut fall);
        fall.step(number);
        fall.hashes()
    };
    (0..STEPS).map(step).collect()
}

fn agree(way: &str, one: &[[u64; 2]], other: &[[u64; 2]]) {
    let first = one.iter().zip(other).position(|(one, other)| one != other);
    assert_eq!(first, None, "{way}: another state from this step on, the physics or the world");
}

#[test]
fn falling_figures_need_all_that_threads_share() {
    let mut fall = Fall::new();
    let (mut touching, mut fast, mut crossing, mut broken, mut asleep) = (0, 0, 0, 0, 0);
    for number in 0..STEPS {
        fall.step(number);
        assert_eq!(fall.physics.problems(), []);
        touching = touching.max(fall.physics.contacts().len());
        // Rapier calls a body fast from half its radius in a step on.
        let limbs = fall.limbs.iter().zip(LIMBS.iter().cycle());
        let quick = limbs.filter(|(limb, (_, _, radius, ..))| {
            fall.world.get::<Body>(**limb).unwrap().velocity.length() / 60. > f64::from(*radius)
        });
        fast = fast.max(quick.count());
        let height = |limb: &&Entity| (fall.world.get::<Transform>(**limb).unwrap().position.y - PLATFORM).abs();
        crossing = crossing.max(fall.limbs.iter().filter(|limb| height(limb) < 0.1).count());
        broken += fall.physics.events().iter().filter(|event| matches!(event, Event::Broke { .. })).count();
        if SLEEPY.contains(&number) {
            asleep += fall.limbs.iter().filter(|limb| !fall.physics.is_asleep(**limb)).count();
        }
    }
    // Rapier shares out more than 64 pairs, and the sweeps of 64 fast bodies or more.
    assert!(touching > 2 * 64 && fast > 2 * 64, "only {touching} pairs and {fast} fast limbs");
    assert!(
        crossing > 10 && broken == 1 && asleep > 100,
        "{crossing} in the platform, {broken} broken, {asleep} awake"
    );
    let below = |limb: &Entity| fall.world.get::<Transform>(*limb).unwrap().position.y < PLATFORM - 1.;
    assert!(fall.limbs.iter().all(below), "some did not pass the platform");
}

#[test]
fn falling_figures_are_the_same_with_any_number_of_threads() {
    let teams = teams();
    let one = run(None, |_, _| ());
    for team in &teams[1..] {
        let threads = team.as_ref().unwrap().threads();
        agree(&format!("{threads} threads"), &one, &run(team.as_ref(), |_, _| ()));
    }
    // Another number of threads in every step.
    let changing = |number: usize| teams[number % teams.len()].as_ref();
    agree("changing", &one, &run(None, |number, fall| fall.physics.step_with(changing(number))));
    // In the air, in the platform and in the heap.
    let breaks = [20, 39, 71, 100];
    let saved = |number, fall: &mut Fall| {
        if breaks.contains(&number) {
            *fall = fall.again();
        }
        fall.physics.step_with(changing(number));
    };
    agree("after a save", &one, &run(None, saved));
    let cloned = |number, fall: &mut Fall| {
        if breaks.contains(&number) {
            *fall = fall.clone();
        }
        fall.physics.step_with(changing(number));
    };
    agree("in a clone", &one, &run(None, cloned));
    let last = state_hash(&one.last().unwrap().to_vec());
    assert_eq!(last, 0x673e_874e_f1c5_7a7e, "pinned, see `same_with_any_number_of_threads`: {last:#x}");
}
