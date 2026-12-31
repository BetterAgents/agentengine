//! Several steps at once, in one team and in Rayon. Each has to end, and in the state that one thread gives.
use super::*;
use agentengine_core::{Vec3, jobs::attempt};
use agentengine_physics::{Body, Collider, Physics};
use agentengine_world::Transform;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Runs the rest of a test in a program of its own, and ends that when it takes far too long. Threads that wait for
/// each other would stop all tests otherwise. A test gives its own name.
fn ends(name: &str, work: impl FnOnce()) {
    const LIMIT: Duration = Duration::from_secs(60);
    const CHILD: &str = "AGENTENGINE_STEPS_TOGETHER";
    if std::env::var_os(CHILD).is_some() {
        return work();
    }
    let name = format!("threads::together::{name}");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([&name, "--exact", "--nocapture"])
        .env(CHILD, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut late = false;
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > LIMIT {
            late = true;
            child.kill().unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    let text = [output.stdout, output.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).concat();
    assert!(!late, "no end after {LIMIT:?}, the steps wait for each other for good:\n{text}");
    assert!(output.status.success() && text.contains("1 passed"), "{text}");
}

struct Scene {
    world: World,
    physics: Physics,
}

impl Scene {
    /// Balls that fly beside each other and touch nothing. Such a step does little but care for the tree, so that
    /// steps at once wait for that all the time.
    fn swarm(count: usize) -> Self {
        let mut scene = Self { world: World::new(), physics: Physics::new() };
        let side = (count as f64).cbrt().ceil() as usize;
        for i in 0..count {
            let at = Vec3::new((i % side) as f32, (i / side / side) as f32, (i / side % side) as f32) * 3.;
            let velocity = Vec3::new((i * 7 % 13) as f32 * 0.2 - 1.2, 0., (i * 5 % 11) as f32 * 0.2 - 1.);
            scene.add(at, Collider::ball(0.3), velocity);
        }
        scene
    }
    /// Boxes that fall on each other.
    fn heap(count: usize) -> Self {
        let mut scene = Self { world: World::new(), physics: Physics::new() };
        let ground = scene.world.spawn("ground");
        scene.world.with(ground, Transform::at(Vec3::new(0., -0.5, 0.)));
        scene.world.with(ground, Collider::cuboid(Vec3::new(60., 1., 60.)));
        for i in 0..count {
            let at = Vec3::new((i % 6) as f32 * 1.1, 0.6 + (i / 36) as f32 * 1.2, (i / 6 % 6) as f32 * 1.1);
            scene.add(at, Collider::cuboid(Vec3::ONE), Vec3::ZERO);
        }
        scene
    }
    fn add(&mut self, at: Vec3, collider: Collider, velocity: Vec3) {
        let one = self.world.spawn("");
        let body = Body { velocity, can_sleep: false, ..Body::dynamic() };
        self.world.with(one, Transform::at(at)).with(one, collider).with(one, body);
    }
    fn run(mut self, threads: Threads, steps: usize) -> [u64; 2] {
        self.physics.step_with(threads);
        for _ in 0..steps {
            self.physics.step(&mut self.world);
        }
        [state_hash(&self.physics), state_hash(&self.world)]
    }
    fn on_one_thread(self, steps: usize) -> [u64; 2] {
        self.run(Some(&Arc::new(Team::new(1))), steps)
    }
}

/// Steps the scenes at once, each on a thread of its own, and compares the states.
fn at_once(threads: Threads, steps: usize, scenes: &[(fn() -> Scene, [u64; 2])]) {
    let name = threads.map_or("the threads of the program".into(), |team| format!("{} threads", team.threads()));
    std::thread::scope(|scope| {
        for (number, (scene, one)) in scenes.iter().enumerate() {
            let name = &name;
            scope.spawn(move || {
                let state = choosing(Rc::new(true), || scene().run(threads, steps));
                assert_eq!(state, *one, "copy {number} with {name}");
                println!("copy {number} with {name} has ended");
            });
        }
    });
}

#[test]
fn copies_that_step_at_once_end() {
    ends("copies_that_step_at_once_end", || {
        const STEPS: usize = 600;
        let swarm = || Scene::swarm(300);
        let one = (swarm as fn() -> Scene, swarm().on_one_thread(STEPS));
        // As many copies as threads would hang without the rule that one step has the team, and so would more.
        for (threads, copies) in [(1, 3), (2, 2), (2, 5), (4, 8)] {
            at_once(Some(&Arc::new(Team::new(threads))), STEPS, &vec![one; copies]);
        }
        // The physics shares out a step only if much touches.
        let heap = || Scene::heap(500);
        at_once(None, 100, &[(heap as fn() -> Scene, heap().on_one_thread(100)); 12]);
    });
}

#[test]
fn large_and_small_steps_mix() {
    ends("large_and_small_steps_mix", || {
        const STEPS: usize = 150;
        let scenes: [fn() -> Scene; 4] =
            [|| Scene::swarm(400), || Scene::heap(10), || Scene::heap(400), || Scene::swarm(30)];
        let scenes = scenes.map(|scene| (scene, scene().on_one_thread(STEPS)));
        let twice = [scenes, scenes].concat();
        at_once(None, STEPS, &twice);
        at_once(Some(&Arc::new(Team::new(2))), STEPS, &twice);
    });
}

#[test]
fn a_panic_leaves_the_threads_to_the_next_step() {
    ends("a_panic_leaves_the_threads_to_the_next_step", || {
        const STEPS: usize = 200;
        let one = Scene::swarm(300).on_one_thread(STEPS);
        let team = Arc::new(Team::new(2));
        let mut scene = Scene::swarm(300);
        scene.physics.step_with(Some(&team));
        for step in 0..STEPS {
            if step % 10 == 0 {
                // A game has no code of its own inside a step, so this stands for a mistake in the physics.
                assert_eq!(attempt(|| team.together(|| rayon::join(|| (), || panic!("in the test")).0)), None);
                assert_eq!(team.together(rayon::current_num_threads), 2);
            }
            scene.physics.step(&mut scene.world);
        }
        assert_eq!([state_hash(&scene.physics), state_hash(&scene.world)], one);
    });
}

#[test]
fn a_copy_may_go_while_others_step() {
    ends("a_copy_may_go_while_others_step", || {
        const STEPS: usize = 200;
        let one = Scene::swarm(300).on_one_thread(STEPS);
        let team = Arc::new(Team::new(2));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for steps in 0..10 {
                    Scene::swarm(300).run(Some(&team), steps);
                }
            });
            for _ in 0..2 {
                scope.spawn(|| {
                    let mut scene = Scene::swarm(300);
                    scene.physics.step_with(Some(&team));
                    for step in 0..STEPS {
                        if step % 20 == 7 {
                            // Go on with a copy. What it was made from goes right after a step.
                            scene = Scene { world: scene.world.clone(), physics: scene.physics.clone() };
                            scene.physics.step_with(Some(&team));
                        }
                        scene.physics.step(&mut scene.world);
                    }
                    assert_eq!([state_hash(&scene.physics), state_hash(&scene.world)], one);
                });
            }
        });
    });
}

#[test]
fn all_workers_of_rayon_may_step_at_once() {
    ends("all_workers_of_rayon_may_step_at_once", || {
        const STEPS: usize = 60;
        let one = Scene::heap(400).on_one_thread(STEPS);
        for threads in [None, Some(&Arc::new(Team::new(2)))] {
            let run = || choosing(Rc::new(true), || Scene::heap(400).run(threads, STEPS));
            assert_eq!(rayon::scope(|_| run()), one);
            let all = rayon::broadcast(|_| run());
            assert!(all.iter().all(|state| *state == one), "{all:x?} and not {one:x?}");
        }
        // Also from inside the team itself.
        let team = Arc::new(Team::new(2));
        let both = team.together(|| rayon::broadcast(|_| Scene::heap(400).run(Some(&team), STEPS)));
        assert_eq!(both, [one; 2]);
    });
}
