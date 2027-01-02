# agentengine-physics

Bodies, colliders, joints and characters are components of a [`World`](../world). Save, hash and replay
`Physics` with it. The same steps give the same bits in space and in the plane, with any number of threads.

```rust
use agentengine_core::{Vec2, Vec3};
use agentengine_physics::*;
use agentengine_world::{Transform, Transform2, World};

let (mut world, mut physics) = (World::new(), Physics::new());
// A collider without a body is scenery. Sizes are whole edges.
let floor = world.spawn("floor");
world.with(floor, Transform::at(Vec3::new(0., -0.5, 0.))).with(floor, Collider::cuboid(Vec3::new(40., 1., 40.)));
let crate_ = world.spawn("crate");
world.with(crate_, Transform::at(Vec3::new(4., 2., 0.))).with(crate_, Collider::cuboid(Vec3::ONE).on("prop"));
world.with(crate_, Body { mass: 20., ..Body::dynamic() });
let coin = world.spawn("coin");
world.with(coin, Transform::at(Vec3::new(2., 1., 0.))).with(coin, Collider::ball(0.4).sensor());
let player = world.spawn("player"); // Without a collider it gets a capsule 1.8 metres high.
world.with(player, Transform::at(Vec3::new(0., 1., 0.))).with(player, Character::default());
let lamp = world.spawn("lamp"); // It hangs from a point one metre above its middle.
world.with(lamp, Transform::at(Vec3::new(-4., 3., 0.))).with(lamp, Collider::ball(0.2)).with(lamp, Body::dynamic());
world.insert(lamp, Joint::to_world(JointKind::Ball).at(Vec3::UP));

let mut coins = 0;
for _ in 0..120 {
    let character = world.get_mut::<Character>(player).unwrap();
    character.walk = Vec3::new(3., 0., 0.); // Set `jump = 5.` to jump.
    physics.step(&mut world); // Once in each step of the game.
    coins += physics.entered(coin).filter(|touch| touch.b == player).count();
}
assert_eq!(coins, 1);
assert_eq!(world.get::<Character>(player).unwrap().ground, Some(floor));
assert_eq!(physics.problems(), []); // What could not be done, with a fix. Look here first.

let hit = physics.ray(Vec3::new(0., 5., 9.), Vec3::DOWN, 100., &Filter::all().without(player)).unwrap();
assert_eq!((hit.entity, hit.distance), (floor, 5.));
physics.hit(crate_, Vec3::new(0., 100., 0.)); // Works in the next step, as do `push`, `turn` and `explode`.
let lines = physics.overlay(&Show::default()); // Give these to whatever draws lines.

// A flat game: the same names with a 2, Y up, angles in degrees. Here 100 units are a metre.
let (mut world, mut physics) = (World::new(), Physics2::with_unit(100.));
let ball = world.spawn("ball");
world.with(ball, Transform2::at(Vec2::new(0., 200.))).with(ball, Collider2::ball(30.)).with(ball, Body2::dynamic());
physics.step(&mut world);
```

| Component | What it does |
|---|---|
| `Body` | `dynamic()`, `kinematic()` or `fixed()`; velocity, mass or density, damping, locked axes |
| `Collider` | `cuboid`, `rect`, `ball`, `capsule`, `hull`, `line`, `model`, or any `Shape`: also cylinder, cone, mesh, heights, compound. `.sensor()`, `.one_way()`, `.on(layer)`, `.hitting(layers)` |
| `Joint` | Fixed, hinge, slider, ball, spring, rope, limb; limits, motors, a strength at which it breaks. Both bodies of a `Limb` stop with their neighbours at a wall instead of alone, also after the joint is gone |
| `Character` | Walks, jumps, crouches, slopes, steps, corners, lifts, a pull of its own; pushes bodies. In space with `Agile` beside it: swims, dives (`step_in` tells of the water), climbs each `Ladder` and what is `Climbable`, hangs from ledges, pulls itself up, vaults |

- Use `ray`, `ray_all`, `cast`, `overlap`, `closest` for shapes and `events`, `entered`, `left`, `contacts`, `touching` for contacts.
  Also `is_asleep`, `mass`, `depths`, `joint_position`, `joint_force`, `joint_anchors`. For sound, `wall` checks a ray, `sound_walls` visits obstacles in a box and `buried` names the scenery that a place is in or under.
  Paths use `scenery` with `surface` for fixed obstacles and `moving` for others. In the plane use `scenery2`, `block2`, `moving2`. `add_tiles` makes one collider of many models in space, such as chunks of ground. A change costs as much as the tiles that differ.
- `types(&mut types)` registers the components. Agents read `physics/counts`, `physics/contacts`, `physics/problems` and `physics/bodies/<name>`, and write `physics/gravity` or `physics/crowd_limit`.

## Rules

- Each step reads component changes and writes places and velocities back. `sync` takes changes over without a step.
- On a worker, `physics.prepare_colliders(&world)` builds shapes from a local world and its models. Combine batches
  with `PreparedColliders::extend`. Install components and `batch.install_models(&mut physics)` on the chosen tick.
  `physics.sync_prepared(&mut world, &batch)` assigns handles as in `sync` and rebuilds missing or changed shapes.
- For small 3D saves, use `batch.install_models_from(&mut physics, key)` as the install step before combining.
  Load with `reader.give(Arc::new(ColliderResolver::new(resolve)))`. Rebuild the same batch per key, return a fault,
  or allow others with `may_change()`. An active key preserves edits: see `model_sources()`, `release_models_from(key)`.
- A collider attached below a body belongs to it, however deep. A body stays where it is in the world when an
  entity above it moves. The scale counts for shapes. A round shape takes the largest one.
- Copies share prepared shapes. Ordinary saves of another version restart from components with a note.
- Events are sorted by entity, endings first. A shape can change while something lies on it: that wakes, and is told only if the two part. Whoever becomes a compound inside a one-way platform ends up on top of it. [Prediction](../../docs/Prediction.md) uses `stride` and `walking` on ground that stands still, and blocks of it can change.

## What goes wrong

- **Units.** In pixels use `Physics2::with_unit` and `Character2::with_unit`, or everything floats and sinks. `Vec2::UP` is up on a screen: here up is `Vec2::new(0., 1.)`. Sizes and places go up to 10,000,000, and what moves and is thin up to 100 km.
- **Mass** is 1 kg unless given. Something 100 times heavier on top of something light sinks in a little, 1,000 times heavier squeezes it out.
- **Moving scenery** by its transform carries nobody. Give it `Body::kinematic()` and a velocity or a place in each step.
- **Hollow shapes** (mesh, heights, line) are for scenery, bodies need a hull. Cut up triangles as long as a kilometre. A moving body that covers 40,000 triangles costs 10 to 100 ms a step.
- **Speed.** Scenery stops fast bodies. Other bodies only do with `continuous`, and 400 metres per second is the most: use `ray` for bullets. Characters never go through.
- **A ray** hits what it starts in: leave out who asks. A layer has to be wanted by both sides.
- **A pile on steep ground** can creep for a long time, and one body that moves keeps awake all that it touches.
- **Many bodies in one place**, such as all crates spawned at one point, are slow: each touches all others. Put back there in each step, 96 cost 1.5 ms a step, 250 cost 15 and 500 cost 123. With 2,000 one step took over a minute and 10 GB. Spawn them apart. If others put things into your world, set `physics.crowd_limit = 24`, which is off (0) by default. A body with more than 24 others of about its size as deep in it as half of that size is then **crowded**. Crowded ones pass through each other until they are apart. The ground, walls and all others hold them. If the pairs of a step still cost more than 3,000 and 8 for each deep body, fewer others are enough in the heaps that cost the most. The first four of a crowd stay solid if the step can take it. What fills little of its own box, such as a cup or a plate askew in it, has to be deeper, and what is inside of a hollow thing is not deep in it. Ordinary heaps stay as they are, but 300 slices of a round pane, which all meet in its middle, count as a crowd and fall differently. `problems` tells of a crowd, and `physics/counts/crowded` how large it is. After a change to 0 a crowd that sleeps stays one until it wakes.
- **What the limit costs and leaves**, middle / longest in ms. Active heaps without a crowd take up to 8 % longer, and piles of thin things 16 to 21 %. 500 put back to one point in each step take 4.2 / 13, 1,000 15 / 31, 2,000 53 / 100, 5,000 304 / 763, because Rapier lists all pairs of boxes. Of 2,000 one fell through the ground. 1,000 with two colliders each 79 / 135, and 1,000 hulls of 200 points 364 in the first step. 500 thin rods crossed in a star 12 / 32, and 24 characters 18 / 29, but 64 only 0.9 / 1.0, as 24 are no crowd yet. Fixed ones and sensors in one place have no limit, because a body may need each of them: 250 bodies on 250 fixed ones 32 / 165, on 1,000 288 / 1,905, and 500 moving sensors 7 / 125. Up to 64 can hide on a corner of the grid that looks for crowds, and no corner is at a whole or half number.
- **`iterations` of a body** hold for all that touches it or is joined to it, so one body with 100 can make a large heap 25 times as slow. Only with a `crowd_limit` there is a limit for that too: 600,000 a step, times one contact or joint. 100 get fewer from 6,000 contacts on, 50 from 12,000, 20 from 30,000, and 8 never. A crowd anywhere counts as if it wanted the most. `problems` tells of it.

## How fast

Milliseconds on an Apple M5 Pro, from `cargo run --release -p agentengine-physics --example physics_times`. There four threads share a step with much to do. By default all steps have one thread: only a `jobs::Chooser` shares them out, as the window of `agentengine-game` does while that saves time. A small game pays up to about 15 µs a tick for the feature `threads`, if it draws between the ticks: about half to make a pool of one thread for each step, and the rest in Rapier's code for several threads, both with cold caches. With warm ones it is 1 to 2 µs. While other programs keep every core busy, a shared step takes 5 to 8 times as long as one on one thread:
| | |
|---|---|
| 1,000 / 5,000 active boxes in a heap | 0.53 / 2.6, with one thread 1.0 / 6.4 |
| 5,000 boxes in a settled pile, asleep / kept awake | 0.14 / 2.4, with one thread 0.14 / 6.4 |
| 300 characters against 300 on a floor / on hills | 0.5 / 1.1, as balls or capsules. Other shapes take longer |
| 10,000 rays into the pile | 2.5 |
| Hash / save / load of the pile | 7 / 41 / 35, 9.4 MB |

The features `space` and `flat` build one dimension each. Test with `cargo test -p agentengine-physics`, also without `threads`: `--no-default-features --features space,flat`. There bodies moved the same way in all scenes tried, but the bytes of `Physics` can differ. So compare hashes and recordings only between builds with the same choice. Without `agentengine-game`, a panic in Rapier's solver on several threads hangs: see `jobs::never_returns`. With it the program ends, also after a panic while the solver prepares, and in a stripped build after any panic on a thread of the team, although those would come back.
