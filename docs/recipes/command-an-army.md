# How does the player select units with a box and send them somewhere?

<!-- world: space -->
<!-- words: RTS, real-time strategy, strategy game, select units, box select, selection box, marquee, rubber band, drag select, multi-select, unit selection, control groups, right click to move, attack move, formation, command, army, tactics, edge scrolling, pan camera, StarCraft, Age of Empires -->

First `agentengine add system/orders character/knight`. The left button chooses, with a click or a box. The right one sends whoever is
chosen, or attacks an enemy, and dragged it draws the front of the formation. Shift adds and takes away, Ctrl and a number
gives a group its number, and the number alone chooses it. The view moves with WASD and at the edges of the picture.

```toml
# In place of the old one:
[entities.player]
at = [0, 0, 6]
commander = { player = true, team = "us" }

# In place of the old one:
[entities.camera]
prefab = "camera-top"
[entities.camera.rig]
target = "player"
distance = 26
mouse = 0
fades = 0
ahead = 0
dead_zone = [0, 0]
damping = 0.12
limits = { from = [-40, -5, -40], to = [40, 20, 40] }      # The view stays in there.

[entities.soldier]
prefab = "soldier"
at = [[-4, 0, 2], [-2.5, 0, 2], [-1, 0, 2], [-4, 0, 3.5], [-2.5, 0, 3.5], [-1, 0, 3.5]]

[entities.raider]
prefab = "soldier"
at = [[9, 0, 0], [9, 0, 1.5]]
health = { most = 30, team = "them" }
look.colors = { "#d93e43" = "#303036" }
```

```toml
# In `assets/prefabs/soldier.toml`:
extends = "knight"                          # Any figure will do. It strikes if its graph has a `strike`.
walker = { speed = 3.6 }
health = { most = 60, team = "us" }
unit = { reach = 0.7, harm = 12 }
```

```rust
// At the top of `src/state.rs`:
use crate::kit::{health, orders};
// In `settings`:
orders::Wish::keys(&mut settings.bindings);
// In `enum Command`:
Orders(orders::Wish),
// In `controls`:
send.extend(orders::Wish::read(&self.world, input, &self.physics).map(Command::Orders));
// In `step`, with the other commands:
Command::Orders(wish) => wish.give(&mut self.world),
// In `step`, before the physics:
let told = orders::step(&mut self.world, step, &self.physics, &self.navigation.mesh);
let mut hits = told.hits;
hits.extend(health::step(&mut self.world));
self.raiders = self.world.all::<health::Health>().filter(|(_, own)| own.team == "them" && !own.is_down()).count() as u32;
// In `struct State`:
raiders: u32,
// In `Ok(Self { .. })` of `new`:
raiders: 0,
// In `impl Game for State`:
fn draw(&self, frame: &mut Frame) {
    orders::draw(&self.world, frame);
}
// In place of `if self.menu || self.is_won()`:
Mouse::Visible
```

To choose in a way of your own, `input.at(place)` in `controls` tells where a place of the world is in the picture, or
`None` behind the camera: who is in a box is `corner.x < at.x && at.x < other.x`, and the same for `y`. An order without
the piece is a [group](move-a-group.md).

```sh
agentengine run "step 20; input pointer 300 100; hold choose; step 2; input pointer 800 600; step 2; shot; release choose; step 2; send orders { order = { attack = 'raider-1' } }; until raiders == 1 --max 1500; expect world/player/commander/chosen/5 there; expect raiders == 1"
```
