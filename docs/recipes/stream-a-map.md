# How do I stream a map and bring in a room at its door?

<!-- world: space -->
<!-- words: open world, level streaming, chunk, grid, cell, anchor, interior, world partition, shader stutter, hitch, warm up, Unloaded in play -->

First `agentengine add level/wayside`. Keep the player and camera in the permanent scene. Give the
player an anchor. Use world coordinates in each square. Here `-1_0` covers X from -32 to 0 and Z
from 0 to 32, including the lower edges. The walls stay there as the separate room comes and goes.

```toml
# In `assets/scenes/main.toml`, add to the existing player:
[entities.player]
anchor = {}

# In `assets/maps/fields.toml`:
cell = 32
near = 12                     # Metres to a square or the nearest opening.
ahead = 6                     # Ticks before an arrival can begin.
always = ["main"]
cells = "fields/*"
[places.kitchen]
scene = "kitchen"
doors = ["house.door", "house.window-1", "house.window-2"]

# In `assets/scenes/fields/-1_0.toml`:
[entities.house]
prefab = "wayside/cottage"
at = [-24, 0, 6]
transform.rotation = [0, -90, 0]

# In `assets/scenes/kitchen.toml`:
[entities.inside]
prefab = "wayside/kitchen"
at = [-24, 0, 6]
transform.rotation = [0, -90, 0]
```

In `src/state.rs` store a map and give the game both accessors. The engine advances the map
before `Game::step`. Use `self.map.world` in your systems and `map/world/player` in scripts and tests.

```rust
// In place of `pub world: World`:
pub map: Map,
// In place of `fn new(start`:
fn new(start: &mut Start) -> Result<Self> {
    let map = start.map("fields")?;
    Ok(Self { map, physics: Physics::new(), navigation: Navigation::default(), taken: 0, menu: false })
}
// In place of `fn world(&self)`:
fn map(&self) -> Option<&Map> { Some(&self.map) }
// In place of `fn world_mut(&mut self)`:
fn map_mut(&mut self) -> Option<&mut Map> { Some(&mut self.map) }
// In place of `step.navigate(`:
step.navigate(&mut self.map.world, &mut self.navigation, &mut self.physics);
// In place of `step.physics(`:
step.physics(&mut self.map.world, &mut self.physics);
```

If the other rules of the bare game still refer to `self.world`, these two implementations
let them find it on the map. Skip this block if you changed all those uses to `self.map.world`.

```rust
// At the end of `src/state.rs`:
impl std::ops::Deref for State {
    type Target = Map;
    fn deref(&self) -> &Map { &self.map }
}
impl std::ops::DerefMut for State {
    fn deref_mut(&mut self) -> &mut Map { &mut self.map }
}
```

The house already has an `opening` on each gap. Match the room’s position and rotation to the
house. Use `Option<Entity>` for links across cells. They go empty while the other cell is away.

In a bare game, turn left and walk to the house. The shell arrives first. The furniture appears
as you approach a door or window.

```sh
agentengine run "send look yaw=90 pitch=3; step 15; expect map/world/house there; expect map/world/inside gone; hold w; step 200; release w; step 12; expect map/world/inside there; shot"
```

A cell may bring the first `mirror_room`, `air`, `probes`, cloudy `sky`, `emitter` or flat sprite of the
map. The map loads for all of them before its first picture, so nothing stutters at the door. What only
your code adds needs a prefab that says so, here in `assets/prefabs/steam.toml`:

```toml
spawned = true                              # Loaded with the map, though no cell has it.
air = { size = [4, 2, 4], density = 0.4 }
```

For tiled terrain, a second moving anchor and a return using `map.hold` and `map.release`,
see `agentengine kits start/countryside`. In that example, 18 ticks of `ahead` and a 2 m terrain
grid kept waits under a tick on an Apple M5 Pro. Check your own route after changing the scenery.
