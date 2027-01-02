# How does somebody climb a ladder in space?

<!-- world: space -->
<!-- words: ladder, climb, climbing, rungs, rope, vine, pole, net, lift, up and down, LadderVolume, MOVE_Custom, OnTriggerStay, climb ladder 3D -->

A `ladder` is an entity of its own: its foot is at its place, one climbs on its +Z side and steps off at its upper end,
level with the floor there. Who is `agile` and walks into it climbs: towards it is up, away from it is down. At the top
it pulls itself onto the floor, and back over the edge it takes the ladder down. In the plane see the recipe `ladder`.

```toml
[entities.tower]
at = [-9, 2, 6]
mesh.box.size = [4, 4, 4]
material.color = "#b98d6b"
solid = {}

[entities.ladder]                           # As a child of a lift or a ship it goes along.
at = [-9, 0, 8.1]
ladder = { size = [0.6, 4] }
parts.rail = { at = [[-0.3, 2, 0], [0.3, 2, 0]], mesh.box.size = [0.06, 4, 0.06], material.color = "#8a5a35" }
parts.rung = { at = { line = 13, from = [0, 0.3, 0], to = [0, 3.9, 0] }, mesh.box.size = [0.6, 0.04, 0.04], material.color = "#c98d55" }

[entities.player]
agile = { climb_speed = 1.6 }
```

```rust
// In `step`, before the physics:
self.world.each::<(&mut Player, &mut Character, &Agile)>(|_, (player, character, agile)| {
    // With the stick ahead it goes up, wherever the camera looks.
    character.walk = agile.steer(walk, character.walk);
    // A fresh press of the key leaps off.
    if agile.holds() && player.wants == 8 {
        (player.wants, character.jump) = (0, 5.);
    }
});
```

`character.drop = true` lets go at once. `agile.climb = false` keeps somebody off all ladders, such as with full hands.
Rungs need no collider. Every figure of a person climbs them, with hands and feet on rungs that are 0.3 m apart, or
plays its own clip `ladder`. `player/agile/mode` is `ladder` meanwhile.

```sh
agentengine run 'set world/friend/walker/goal {"point": [-7, 0, -4]}; set world/player/transform/position [-9, 0, 9.5]; axis ahead 1; until world/player/agile/mode == ladder; step 70; shot; until world/player/agile/mode == free; step 20; expect world/player/transform/position/y > 3.9; expect world/player/character/on_ground == true' --eye -5,3,12 --target -9,2,8
```
