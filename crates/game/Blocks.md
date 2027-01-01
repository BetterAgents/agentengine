# Ground of blocks

Ground that the game digs away and builds up: caves, tunnels, walls that break, houses of a player. The recipe
[dig-and-build](../../docs/recipes/dig-and-build.md) has a whole small game.

```toml
[entities.ground]
solid = {}
blocks.size = 1                                 # Metres along a side of a block. 1 if it is left out.
blocks.kinds.stone = { like = "stone" }
blocks.kinds.grass = { color = "#5f9a4a" }
blocks.sides.grass = { color = "#8a6244" }      # Another look for the four sides and the bottom.
blocks.cells = [                                # One after the other.
    { at = [-32, -8, -32], size = [64, 8, 64], kind = "stone" },
    { at = [-32, 0, -32], size = [64, 1, 64], kind = "grass" },
    { at = [-3, -4, -3], size = [6, 5, 6] },    # Without `kind` it is dug out.
]
```

The cell `[0, 0, 0]` begins at the entity and goes to the right, up and back. The entity can stand anywhere, be turned and
scaled. A kind without an entry in `kinds` has the material of `assets/materials` with its name.

Hills and caves come from code. The same seed makes the same ground on every computer:

```rust
use agentengine_game::{Blocks, land::Noise, prelude::*};

fn ground(blocks: &mut Blocks, seed: u64) {
    let (hills, caves) = (Noise::new(seed).layers(4), Noise::new(seed + 1).layers(2));
    for (x, z) in (-32..32).flat_map(|x| (-32..32).map(move |z| (x, z))) {
        let top = (9. * hills.flat(Vec2::new(x as f32, z as f32) / 40.)).round() as i32;
        for y in -24..=top {
            let is_cave = caves.at(Vec3::new(x as f32, y as f32 * 1.6, z as f32) / 12.) > 0.3;
            let kind = if y == top { "grass" } else { "stone" };
            if !is_cave || y == -24 {
                blocks.set([x, y, z], kind);
            }
        }
    }
}
```

In `new` it is called with `world.get_mut::<Blocks>(ground)` and `start.seed`.

| In `step` | |
| --- | --- |
| `Block::hit(&world, &hit)` | The block that a ray or a cast of the physics has hit. Nobody has to add half a normal to a point |
| `block.dig(&mut world)` | Takes it away and answers with its kind |
| `block.build(&mut world, "stone")` | Lays one onto the side that was hit. `false` if there is one |
| `block.kind(&world)`, `block.beside()` | What it is, and the cell before the side that was hit |
| `block.place(&world, cell)` | The middle of a cell in the world, and how long a side is there |
| `Blocks::blast(&mut world, at, 3.)` | Takes away all in a ball, of every ground, and answers with the place and kind of each |
| `Blocks::around(&world, at, 3.)` | The entity and the cell of each of them, for a blast that leaves some kinds standing |
| `world.get_mut::<Blocks>(ground)` | All blocks, by cell. See below |

A cell is an `[i32; 3]`. `agentengine describe land::grid::Cells` tells all about these:

```rust
# use agentengine_game::{Blocks, prelude::*};
fn change(blocks: &mut Blocks) {
    blocks.set([3, 0, 2], "stone");
    let kind: Option<&str> = blocks.get([3, 0, 2]);
    let gone: Option<String> = blocks.clear([3, 0, 2]);
    blocks.fill([0, 0, 0], [8, 2, 8], "earth");                  // From its lowest cell, and its size.
    blocks.clear_box([2, 0, 2], [3, 2, 3]);
    blocks.fill_ball(Vec3::new(4., 6., 4.), 3.5, "stone");       // The middle and the radius in blocks.
    let gone: Vec<([i32; 3], String)> = blocks.clear_ball(Vec3::new(4., 6., 4.), 2.);
    for (cell, kind) in blocks.in_ball(Vec3::new(4., 6., 4.), 3.) {}
    for (cell, kind) in blocks.iter() {}
    let corner_and_size: Option<([i32; 3], [i32; 3])> = blocks.bounds();
    let how_many = blocks.kinds().get("stone").copied().unwrap_or(0);
    let cell = blocks.cell_at(Vec3::new(0.5, 0.5, 0.5));         // In metres, seen from the entity.
    let place = blocks.middle(cell);
}
```

A `Block` can be kept in the state while somebody digs for a while. An agent reads and changes one by its path:
`world/ground/blocks/cells/3,-1,2`.

## What holds

- **The same tick.** What has changed is seen and touched in the tick of the change, and wakes what lay on it.
- **The ways of walkers follow within 30 ticks,** on every computer alike. A look every 15 ticks finds what has changed, and
  the ticks up to the next one share the work.
- **Walkers climb blocks and fit tunnels one block wide** if their ground is made for it. In place of `Navigation::default()`
  write `Navigation::new(NavSettings { step: 1., radius: 0.3, ..Default::default() })?` with `agentengine_game::nav::NavSettings`,
  and give each of them `character.step_height = 1` and `walker.radius = 0.3`. Without it they need the level and two blocks of
  width. A jump down from two blocks or more needs a [link](../nav/README.md).
- **A change costs as much as the chunks that it touches,** of 16 x 16 x 16 blocks, and so do a copy and a hash of the state.
  A chunk looks at its neighbours, so a block at its side is the work of two.
- **What looks the same is drawn at once.** Kinds that only differ in `color` are one draw for each chunk. Each other texture,
  roughness or glow is one more.
- **Saves name the kinds.** Their order in the scene does not matter. If an update gives one up, an old save still loads: its
  blocks stay solid and keep their name, are pink, and the log says so once. In a scene such a name is a mistake.
- **All chunks are one ground.** Who walks from one to the next does not leave it: `physics.entered` and `left` say nothing.
- Blocks in the cells of a [map](Maps.md) come and go with them.

## In a room

Nothing has to be written for the ground. What the host digs, builds and blows up is the same for everybody, in order and
without loss. Whoever comes later or comes back gets what is not as in the scene, the nearest first, while the others play
on. The ground needs a name of its own in the scene, or lies on a root that `network` has, as that of a ship does. The log
of the host tells of ground that guests do not get.

- **The guest who digs sees it at once** if the plan has the rule of the game for its hand:
  `plan.acts(|game, physics, who, input, _| ..)` after `plan.character(..)`. It digs and builds as `step` of the host does
  for this input. If the host comes to something else, its blocks count. [`dig`](../../kits/system/dig/src/dig.rs) has that rule.
- **Nobody stands in a block.** Blocks change in the tick in which the host had its player there. Until the ground around a
  new guest has come, it sees itself as it sees others, and only then walks ahead of the host.
- A guest sends only its input. What it may dig, and how far it reaches, is decided in `step` by the host. A guess of more
  than 4096 blocks in one tick waits for the host.
- Characters that run into each other are not [predicted](../../docs/Prediction.md), and then they do not dig ahead of the
  host either. Give players colliders with `layers = "player", hits = "!player"`.
- Only cells are sent. What a game changes in `kinds`, `sides` or `size` while it runs, guests do not hear of.
- A room takes 32,768 chunks in all, as 1024 x 1024 x 128 blocks, and 16 kB of names of kinds for each ground.

| 48 x 48 x 24 blocks, three players | Bytes a second to each guest |
| --- | --- |
| nobody digs | none more than without blocks |
| one player digs or builds four blocks a second | 68 more |
| a blast of 2,040 blocks | 327 once |

256 x 256 x 64 blocks with hills, caves and ores, which 300 blasts and as many walls have changed. The way there and back
takes 100 ms. Seconds until a late guest walks ahead of the host, and until it has everything:

| | 1 Mbit/s | 10 Mbit/s |
| --- | --- | --- |
| it begins with the ground of the scene and gets what has changed, 22 kB | 0.1 and 0.3 | 0.1 and 0.1 |
| it began with other ground and gets every block, 268 kB | 0.3 and 2.4 | 0.2 and 0.4 |

## Speed

256 x 256 x 64 blocks with caves, five kinds with five textures, eight walkers, 1920 x 1080 on an Apple M5 Pro. The tick, the
processor and the graphics card added up, in milliseconds:

| | middle of 300 pictures | longest |
| --- | --- | --- |
| nobody digs | 3.4 | 3.7 |
| one block in every tick | 8.4 | 11.1 |
| a blast of radius 3 in every tenth tick | 3.5 | 10.2 |
| a blast of radius 3 in every tick | 9.8 | 13.6 |

In a window at 60 Hz the same computer runs at half to three quarters of its speed, because it has so little to do. There one
block in every tick missed 4 of 565 refreshes, a blast in every tenth tick 3 of 566, and rest none.

A copy of this game takes 0.1 ms, its hash 0.2 ms, and a save has 2.5 MB. A player's save is written on another thread.

## Limits

- Blocks are whole cubes with one look for the top and one for the rest. Stairs, doors and plants are entities of their own.
- Blocks are hollow for the physics, so a body that falls or is pushed cannot have them. For a crate use a box.
- A [mod](../../docs/Mods.md) cannot write `blocks`. Give it a command that digs.
- There is no light that flows through blocks. In a cave lamps and `sky.occlusion` make the mood.
  Write `sky.shadow_quality = "medium"` too: as it is, the sun glints on bumpy rock far below the ground.

## Testing

`cargo test -p agentengine-game --lib parts::blocks` plays small grounds: digging, saves, maps, ways and pictures. The cells and the faces
between them are in `agentengine_land::grid`, and the colliders are the tiles of `agentengine-physics`.
