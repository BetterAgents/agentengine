# How does the player hang from a ledge, pull itself up, climb a wall and vault?

<!-- world: space -->
<!-- words: ledge, ledge grab, hang, shimmy, pull up, mantle, mantling, vault, vaulting, parkour, traversal, climb wall, free climbing, cliff, edge, corner, obstacle, Motion Warping, Traversal Component -->

`agile` does it for every `solid`, without a mark on each edge. In the air and walking towards an edge at the height of
the hands it holds on, `walk` along it shimmies, also around corners, and a jump or walking on towards it pulls it up.
What is lower it climbs after a jump in front of it, and with a jump at a run it vaults over what is low and thin. Only
walls have to be named: `climbable`.

```toml
[entities.house]
at = [-10, 1.6, 2]
mesh.box.size = [6, 3.2, 4]
material.color = "#b98d6b"
solid = {}

[entities.cliff]
at = [-18, 3, 2]
mesh.box.size = [6, 6, 4]
material.color = "#8f8f86"
solid = {}
climbable = {}                              # `{ wall = false, ledge = false }` is too smooth for anybody.

[entities.fence]
at = [-10, 0.5, 9]
mesh.box.size = [4, 1, 0.25]
material.color = "#c9a27e"
solid = {}

[entities.player]
agile = {}                                  # `marked = true` holds on only to the ledges of what is `climbable`.
```

```rust
// In `enum Command`:
/// Let go of a ledge or a wall.
Drop,
// In `settings`:
settings.bindings.action("drop", ["c", "pad east"]);
// In `controls`:
if input.pressed("drop") {
    send.push(Command::Drop);
}
// In `step`, with the other commands:
Command::Drop => drop = true,
// In place of `let (mut walk, mut jump) = (Vec2::ZERO, false);`:
let (mut walk, mut jump, mut drop) = (Vec2::ZERO, false, false);
// In `step`, before the physics:
self.world.each::<(&mut Player, &mut Character, &Agile)>(|_, (player, character, agile)| {
    // To the right is along the wall, and ahead is up, wherever the camera looks.
    character.walk = agile.steer(walk, character.walk);
    character.drop = drop;
    // From a ledge a fresh press leads up, or away from it with the stick back. From a wall it leaps off.
    if agile.holds() && player.wants == 8 {
        (player.wants, character.jump) = (0, 5.);
    }
});
```

Every figure of a person does all that without a clip, with its hands at the edge. One of its own with the name `climb`,
`hang`, `pull_up` or `vault` takes its place. Each ability has a switch that may change in every tick: `agile.climb =
has_gloves`. `player/agile` tells the `mode`, what it is `on` and the place of its `hold` seen from there. On what moves
and turns it goes along. To take somebody off, such as after a hit, set `character.drop = true` or `agile.mode =
physics::Mode::Free`: for 0.4 s it holds on to nothing new.

```sh
agentengine run 'set world/friend/walker/goal {"point": [-7, 0, -4]}; set world/player/transform/position [-10, 0, 5]; axis ahead 1; step 20; press jump --for 20; until world/player/agile/mode == hang; axis ahead 0; step 30; axis right 1; step 60; shot; axis right 0; press jump; until world/player/agile/mode == free; step 20; expect world/player/transform/position/y > 3.1' --eye -6,3.5,9 --target -9,2,4
agentengine run 'set world/friend/walker/goal {"point": [-7, 0, -4]}; set world/player/transform/position [-18, 0, 5]; axis ahead 1; until world/player/agile/mode == wall; until world/player/transform/position/y > 5.9; until world/player/agile/mode == free; expect world/player/transform/position/z < 4'
agentengine run 'set world/friend/walker/goal {"point": [-7, 0, -4]}; set world/player/transform/position [-10, 0, 12]; axis ahead 1; until world/player/transform/position/z < 10.2; press jump --for 3; until world/player/agile/mode == vault; until world/player/transform/position/z < 8; expect world/player/transform/position/y < 1.1'
```
