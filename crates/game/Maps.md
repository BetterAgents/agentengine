# A map in a game

Use the [map file and ordinary scene files](../scene/Map.md). Put the player and a camera
in a permanent scene. Give each player `anchor = {}`. A named interior can have several
door entities, one per entrance. The map uses the nearest one.

Store the map in the game. Implement both accessors. Their default world accessors then
give the same world to the camera, the renderer, agents and saving.

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
struct Walk {
    map: Map,
    visits: u32,
}

impl Game for Walk {
    const NAME: &str = "walk";
    type Command = ();

    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { map: start.map("fields")?, visits: 0 })
    }
    fn map(&self) -> Option<&Map> { Some(&self.map) }
    fn map_mut(&mut self) -> Option<&mut Map> { Some(&mut self.map) }

    fn step(&mut self, step: &mut Step<()>) {
        for event in step.cells() {
            if let MapEvent::Came { cell: MapCell::Place(_), .. } = event {
                self.visits += 1;
            }
        }
    }
}
```

The session advances the map once before the game step. A move in this step affects
the next decision. The first decision is on tick 1, so with `ahead = 45` the first
arrival starts on tick 46. Large cells can span several ticks. `step.cell_batches()`
reports the parts applied now. `step.cells()` reports the last part only, as
`MapEvent::Came { cell, ticks_away }` or `MapEvent::Left { cell, tick }`. The game
chooses whether to account for the time away.

Use `self.map.world` for systems such as `step.physics`. To prepare a teleport, call
`self.map.hold(destination.clone())` once and keep the tick it returns. On or after that
tick, move the player, call `step.cut(player)`, and balance the hold with
`self.map.release(&destination)`. Handle a fault from either call with `step.fault`.
For a value held across a departure, use `stays = true` on its entity or hold its cell.
An entity's handle is stable across returns. Check whether it is in the world before
using it.

The tick waits for unfinished work and reports the duration in the log. Only the agreed
tick and the applied work are part of the simulation. A recording, a copy and a save
include the map's decisions and changes. Restoring a save requires the same map inputs.
In development, edits to a map, a cell or a prefab are reloaded together. A bad edit
keeps the last good state.

The renderer shares one upload allowance among the cameras of a picture.
`settings.streaming` defaults to 2 MiB per picture, a 768 MiB resident limit
and a 64 MiB margin when evicting unused data. Doors have priority. An exact
picture waits for complete uploads. In a window a replacement keeps the old
draw until it can take over. See [cell uploads](../render/Drawing.md#cell-uploads).

`drawn` includes `stream.total`, `stream.kinds`, `stream.cells` and
`stream.cached`. Each reports resident, staging, queued and uploaded bytes.
An image used in two cells counts once. `stream.pending` counts unfinished
uploads. `lists` counts changed cell lists and `reused` counts retained objects.
Export keeps `map-shaders.json` beside `assets.pack`. Keep them together so
the player can prepare the materials of distant cells before they arrive.

The [walk example](examples/world_walk/main.rs) accepts `--map` for the same route over
streamed cells. For a state comparison, add `--hashes FILE`. Each tick writes a little-endian
64-bit hash, starting with the setup ticks. `--delay` varies the time available to workers
during that separate run. Start a new process for each value of `RAYON_NUM_THREADS`.
