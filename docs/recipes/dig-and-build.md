# How do I dig into the ground, and build with blocks?

<!-- world: space -->
<!-- words: voxel, voxels, minecraft, mining, mine, dig, tunnel, cave, chunk, chunks, greedy meshing, GridMap, block world, place block, build, sandbox, destructible terrain, terraform, pickaxe, ore -->

`blocks` is a component that knows which block lies where. `solid = {}` lets everybody stand on it. In a step
`Block::hit` tells which block a ray has hit, `dig` takes it away and answers with its kind, and `build` lays one onto the
side that was hit. The hole is seen and touched in the same tick, and it is in the save.

```toml
# In place of the old one:
[entities.ground]
solid = {}
blocks.kinds.grass = { color = "#86ad69" }
blocks.sides.grass = { color = "#8a6244" }      # Below and beside another look than above.
blocks.kinds.earth = { color = "#8a6244" }
blocks.kinds.stone = { color = "#8d939c" }      # `stone = { like = "stone" }` takes it from `assets/materials`.
blocks.kinds.gold = { color = "#e8b93c", metallic = 1, roughness = 0.35 }
blocks.cells = [                                # One after the other. Here the ground ends at the height 0.
    { at = [-40, -12, -40], size = [80, 8, 80], kind = "stone" },
    { at = [-40, -4, -40], size = [80, 3, 80], kind = "earth" },
    { at = [-40, -1, -40], size = [80, 1, 80], kind = "grass" },
    { at = [-20, 0, -6], size = [12, 5, 12], kind = "earth" },  # A hill,
    { at = [-17, 0, -3], size = [6, 3, 6] },                    # hollow inside, because nothing has no `kind`,
    { at = [-15, 0, -3], size = [2, 2, 1], kind = "gold" },     # with gold in it.
]
```

```toml
# In place of the old one:
[entities.camera]
camera.fov = 70
rig = { kind = "eyes", target = "player" }
```

```rust
// At the top of `src/state.rs`:
use agentengine_game::physics::Shape;
// In `struct State`:
/// The kinds of the blocks that the player has dug.
pub bag: Vec<String>,
// In `Ok(Self { .. })` of `new`:
bag: Vec::new(),
// In `enum Command`:
/// Dig the block in the middle of the picture.
Dig,
/// Lay the last one onto it.
Build,
// In `settings`:
settings.bindings.action("dig", ["mouse left", "pad right trigger"]).action("build", ["mouse right", "pad left trigger"]);
// In `controls`:
send.extend(input.pressed("dig").then_some(Command::Dig));
send.extend(input.pressed("build").then_some(Command::Build));
// In `step`, with the other commands:
Command::Dig => {
    if let Some((block, at)) = self.aimed()
        && let Some(kind) = block.dig(&mut self.world)
    {
        self.bag.push(kind);
        step.sound("thud", at);
        step.effect(&mut self.world, "dust", at);
    }
}
Command::Build => {
    if let Some((block, _)) = self.aimed()
        && let Some((middle, size)) = block.place(&self.world, block.beside())
        // Nobody stands there.
        && self.physics.overlap(&Shape::Box { size: Vec3::splat(size * 0.9) }, &Transform::at(middle), &Filter::all()).is_empty()
        && let Some(kind) = self.bag.pop()
    {
        block.build(&mut self.world, &kind);
    }
}
// At the end of `src/state.rs`:
impl State {
    /// The block in the middle of the picture, and where it is hit.
    fn aimed(&self) -> Option<(Block, Vec3)> {
        let (player, eye) = (self.world.find("player")?, Eye::of(&self.world)?);
        let hit = self.physics.ray(eye.place.origin, eye.ahead(), 5., &Filter::all().without(player))?;
        Some((Block::hit(&self.world, &hit)?, hit.point))
    }
}
// In `ui`:
ui.anchor(Anchor::BottomLeft).id("bag").panel(|ui| {
    ui.label(format!("{} blocks", self.bag.len()));
});
```

For an explosion, `Blocks::blast(&mut self.world, at, 3.)` takes away all blocks in a ball and answers with the place and the
kind of each. Walkers find their ways through a new tunnel, half a second later at most. For steps as high as a block and
tunnels one block wide make the ground in `new` with `NavSettings { step: 1., radius: 0.3, ..Default::default() }` of
`agentengine_game::nav`, and give each walker `character.step_height = 1` and `walker.radius = 0.3`. The point to
aim with is in the recipe `first-person`, and `game/Blocks.md` of the engine has all that blocks can do.

In a [room](multiplayer.md) the ground needs nothing: what the host digs, everybody has, also whoever comes later. Let
players send what their hands do in `Input`, with the direction of their view, because the host has no camera of them, and
dig in `step` for the player who sent it. To see the own hole at once and not after the way to the host and back, give the
same function to the plan, after `plan.character(..)`:

    plan.acts(|game, physics, who, input, _| hand(&mut game.world, physics, who, input));

The piece `system/dig` has all of this ready: `agentengine kits system/dig` shows its lines for a room.

```sh
agentengine run "set world/player/transform/position [-14.5, 0, 8]; step 5; press 'mouse left'; step 2; press 'mouse left'; step 2; press 'mouse left'; step 2; send look pitch=-25; step 2; press 'mouse left'; step 2; press 'mouse left'; step 2; expect bag == ['earth', 'earth', 'earth', 'earth', 'earth']; shot; press 'mouse right'; step 2; expect bag == ['earth', 'earth', 'earth', 'earth']"
```
