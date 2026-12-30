//! The number of threads changes no bit, and threads never wait for each other for good. With the feature `threads`,
//! which is on unless a build leaves it out, each scene is stepped with several numbers of threads.
//!
//! **A build without `threads` moves everything the same way in the pinned scenes and in all others that were tried, but
//! the bytes of its [`Physics`](agentengine_physics::Physics) can differ.** Rapier then puts bodies that have changed
//! into its tree in another order. So a hash of the whole state is only good for one of the two builds.
#![cfg(any(feature = "space", feature = "flat"))]
use agentengine_core::jobs::{Chooser, Team, choosing};
use agentengine_reflect::state_hash;
use agentengine_world::World;
use std::{cell::Cell, rc::Rc, sync::Arc};

/// Threads for a step. `None` asks the chooser of this thread before a large one, as in a game. Without one there is one
/// thread.
type Threads<'a> = Option<&'a Arc<Team>>;

/// Every number of threads that this build can have.
fn teams() -> Vec<Option<Arc<Team>>> {
    let numbers: &[usize] = if cfg!(feature = "threads") { &[1, 2, 3, 5, 8] } else { &[] };
    [None].into_iter().chain(numbers.iter().map(|&n| Some(Arc::new(Team::new(n))))).collect()
}

/// Shares out some large steps and others not, as a window does while other programs come and go.
struct Dice(Cell<u32>);
impl Chooser for Dice {
    fn begins(&self, size: usize) -> bool {
        assert!(size > 0);
        self.0.set(self.0.get().wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
        self.0.get() >> 31 == 0
    }
    fn ended(&self, _: bool) {}
}

/// Runs a scene with every number of threads and with one that changes, and compares the hashes.
fn same_with_any_number_of_threads(scene: fn(Threads) -> u64, pinned: u64) {
    let mut hashes: Vec<_> = teams()
        .iter()
        .map(|team| (team.as_ref().map_or("one".into(), |team| team.threads().to_string()), scene(team.as_ref())))
        .collect();
    for seed in 1..4 {
        hashes.push((format!("dice {seed}"), choosing(Rc::new(Dice(Cell::new(seed))), || scene(None))));
    }
    let one = hashes[0].1;
    assert!(hashes.iter().all(|(_, hash)| *hash == one), "the results depend on the number of threads: {hashes:x?}");
    assert!(
        one == pinned,
        "all {} runs of this build agree on {one:#x}, but {pinned:#x} is pinned. If a change of the physics is meant \
         to change results, pin the new hash and run this test also with `--no-default-features --features \
         space,flat`. If not, bodies move in another way in one of the two builds",
        hashes.len()
    );
}

/// A heap of 1,000 boxes that leans and falls apart, large enough to be shared out between threads.
#[cfg(feature = "space")]
fn heap(threads: Threads) -> u64 {
    use agentengine_core::Vec3;
    use agentengine_physics::{Body, Collider, Physics};
    use agentengine_world::Transform;

    let (mut world, mut physics) = (World::new(), Physics::new());
    physics.step_with(threads);
    let ground = world.spawn("ground");
    world.with(ground, Transform::at(Vec3::new(0., -0.5, 0.)));
    world.with(ground, Collider::cuboid(Vec3::new(60., 1., 60.)));
    for i in 0..1000 {
        let (x, y, z) = ((i % 10) as f32, (i / 100) as f32, (i / 10 % 10) as f32);
        let place = Transform::at(Vec3::new(x * 1.02 + y * 0.07, 0.5 + y * 1.01, z * 1.02));
        let one = world.spawn("");
        world.with(one, place).with(one, Body::dynamic()).with(one, Collider::cuboid(Vec3::ONE));
    }
    for _ in 0..180 {
        physics.step(&mut world);
    }
    assert_eq!(physics.problems(), []);
    state_hash(&world.all::<Transform>().map(|(_, place)| *place).collect::<Vec<_>>())
}

/// The same in the plane: a wall of 1,000 boxes.
#[cfg(feature = "flat")]
fn wall(threads: Threads) -> u64 {
    use agentengine_core::Vec2;
    use agentengine_physics::{Body2, Collider2, Physics2};
    use agentengine_world::Transform2;

    let (mut world, mut physics) = (World::new(), Physics2::new());
    physics.step_with(threads);
    let ground = world.spawn("ground");
    world.with(ground, Transform2::at(Vec2::new(0., -0.5))).with(ground, Collider2::rect(Vec2::new(200., 1.)));
    for i in 0..1000 {
        let (x, y) = ((i % 50) as f32, (i / 50) as f32);
        let place = Transform2::at(Vec2::new(x * 1.02 + y * 0.07, 0.5 + y * 1.01));
        let one = world.spawn("");
        world.with(one, place).with(one, Body2::dynamic()).with(one, Collider2::rect(Vec2::ONE));
    }
    for _ in 0..60 {
        physics.step(&mut world);
    }
    assert_eq!(physics.problems(), []);
    state_hash(&world.all::<Transform2>().map(|(_, place)| *place).collect::<Vec<_>>())
}

#[cfg(feature = "space")]
#[test]
fn any_number_of_threads_gives_the_same_in_space() {
    same_with_any_number_of_threads(heap, 0xc346_0cb2_2aa9_7cf6);
}

#[cfg(feature = "flat")]
#[test]
fn any_number_of_threads_gives_the_same_in_the_plane() {
    same_with_any_number_of_threads(wall, 0xe618_7e94_fbcf_a694);
}

#[cfg(feature = "space")]
#[path = "threads/figures.rs"]
mod figures;
#[path = "threads/random.rs"]
mod random;
#[cfg(all(feature = "space", feature = "threads"))]
#[path = "threads/together.rs"]
mod together;
