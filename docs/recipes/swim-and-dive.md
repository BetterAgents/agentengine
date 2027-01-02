# How does the player swim, dive and come out of the water?

<!-- world: space -->
<!-- words: swim, swimming, dive, diving, underwater, breath, oxygen, drown, drowning, lake, pool, sea, river, shore, surface, tread water, MOVE_Swimming, PhysicsVolume, CharacterMovementComponent, WaterBody, buoyancy -->

`agile` beside the `character` does it: who is deep enough in a `water` swims, a `walk` that points down dives, and the
shore or the edge of a pool lead out again. The physics decides that, so nobody has to watch areas. The game only says
which keys mean up and down.

```toml
# In place of the old one:
[entities.ground]
at = [0, -3, 34]
mesh.box.size = [160, 6, 92]                # It ends at z = -12, and the lake begins.
material = { color = "#86ad69", texture = "grid", tile = 4 }
solid = {}

[entities.bed]
at = [0, -6.5, -40]
mesh.box.size = [160, 1, 60]
material.color = "#9a8a62"
solid = {}

[entities.shore]                            # Up to the other side.
at = [0, -3, -31]
mesh.wedge.size = [160, 6.2, 18]
material.color = "#c9b884"
solid = {}

[entities.lake]
at = [0, -0.4, -30]
water = { size = [160, 40] }                # `depth` ends it: below that it is dry, for a tunnel under a lake.

[entities.player]
agile = { swim_speed = 2.5 }                # `swim = false` walks on the bed, `dive = false` stays at the surface.
```

```rust
// In `enum Command`:
/// Down in this tick, in water.
Dive,
// In `settings`:
settings.bindings.action("dive", ["c", "pad east"]);
// In `controls`:
if input.held("dive") {
    send.push(Command::Dive);
}
// In `step`, with the other commands:
Command::Dive => dive = true,
// In place of `let (mut walk, mut jump) = (Vec2::ZERO, false);`:
let (mut walk, mut jump, mut dive) = (Vec2::ZERO, false, false);
// In `step`, before the physics:
let mut drowned = false;
self.world.each::<(&Player, &mut Character, &Agile)>(|_, (_, character, agile)| {
    if agile.swims() {
        character.walk.y = if dive { -2. } else if jump { 2. } else { 0. };
    }
    // A minute of breath. `under` counts the ticks with the head under water, and the rule is that of the game.
    drowned |= agile.under > 60 * 60;
});
if drowned {
    step.log("drowned");
}
```

`player/agile/mode` tells what it does: `free`, `swim` or `dive`. The `flow` of the water takes it along, and `waves`
lift it. Arms and legs swim by themselves, or by clips with the names `swim` and `dive`. In a lake the collider of a
diver is as low as it is wide, so it fits through a cave.

```sh
agentengine run 'set world/friend/walker/goal {"point": [-7, 0, -4]}; set world/player/transform/position [0, 0, -10]; axis ahead 1; until world/player/agile/mode == swim; step 60; hold dive; until world/player/agile/under > 120; release dive; shot; hold jump; until world/player/agile/mode == swim; release jump; until world/player/transform/position/z < -36; expect world/player/character/on_ground == true' --eye 4,-1,-11 --target 0,-2.2,-15
```
