//! Threads change no bit. `cargo test -p agentengine-physics --features threads` steps each heap with several
//! numbers of threads. Without the feature it is stepped once, and has to end in the same pinned state.
#![cfg(any(feature = "space", feature = "flat"))]
use agentengine_reflect::state_hash;
use agentengine_world::World;

/// Runs a scene with every number of threads that this build can have, and compares the hashes.
fn same_with_any_number_of_threads(scene: fn() -> u64, pinned: u64) {
    #[cfg(feature = "threads")]
    let hashes = [1, 2, 3, 5, 0].map(|count| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(count).build().unwrap();
        (pool.current_num_threads(), pool.install(scene))
    });
    #[cfg(not(feature = "threads"))]
    let hashes = [(1, scene())];
    let one = hashes[0].1;
    for (count, hash) in hashes {
        assert_eq!(hash, one, "{count} threads do not give the state that one gives: the results depend on threads");
    }
    assert!(
        one == pinned,
        "all {} runs of this build agree on {one:#x}, but {pinned:#x} is pinned. If a change of the physics is meant \
         to change results, pin the new hash and run this test with and without `--features threads`. If not, the \
         two builds differ",
        hashes.len()
    );
}

/// A heap of 1,000 boxes that leans and falls apart, large enough to be shared out between threads.
#[cfg(feature = "space")]
fn heap() -> u64 {
    use agentengine_core::Vec3;
    use agentengine_physics::{Body, Collider, Physics};
    use agentengine_world::Transform;

    let (mut world, mut physics) = (World::new(), Physics::new());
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
fn wall() -> u64 {
    use agentengine_core::Vec2;
    use agentengine_physics::{Body2, Collider2, Physics2};
    use agentengine_world::Transform2;

    let (mut world, mut physics) = (World::new(), Physics2::new());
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
