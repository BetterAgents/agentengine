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

The first picture of a map loads the pipelines for all its cells, the prefabs that
they scatter and those with `spawned = true`. So a cell can bring the first room with
mirrors, mist, clouds, probes, effect or flat sprite, and nothing compiles in play.
If only code adds one of these, write it in such a prefab. Otherwise the picture
stops with a fault that says so. New materials have to be in a cell. Each of these
features makes the first load longer, and a map without them loads as before.

If a cell can bring the first room with mirrors to a map with `probes` or a sky with `bounce`,
the card needs about 4% more for each picture before that room comes. If cells can take the
map from one grid of probes to several, it needs 1 to 2% more. No other map pays a cost that
can be measured.

## Distant scenery

Run `agentengine cook --far` to prepare the view beyond the live cells.
Playing a map also fills the cache under `.x/far`. An export writes the
`far` folder beside the pack. Ship those files together. Ordinary scene
checks and edits do not have to build the cache.

Each grid cell has a distant version. Groups of 4 by 4 have a coarser one.
The cooker joins stationary, opaque surfaces by material and uses a small
color atlas. Keep rooms in places. Put a visible upright door panel at a
door entity or beneath it, with the closed opening along local X. An empty
marker has no panel. The ground keeps a coarser grid with skirts, and
scattered trees keep a subset of the same placements. The sky can supply
its usual backdrop beyond the grid.

The closest views keep the detail they need. Distant scenery comes from
the files, so put a moving landmark that must stay visible in an always
scene. In a window an edited cell can show its previous distant model with
a warning while the new one cooks. An exact shot waits. The critic reports
an out-of-date model before judging the picture.

`drawn` tells which levels the renderer selected in `stream.coverage`. Each
entry counts pixels out of sixteen before camera culling. For example,
`far/cell_-1_0` represents the grid square immediately west of the origin,
and `far/block_-1_0` represents its group. In the overlap the counts for a
square, its group and the live scene add up to sixteen.

The [walk example](examples/world_walk/main.rs) accepts `--map` for the same route over
streamed cells. For a state comparison, add `--hashes FILE`. Each tick writes a little-endian
64-bit hash, starting with the setup ticks. `--delay` varies the time available to workers
during that separate run. Loading uses its own pool. It takes the cell with the
earliest first batch and shares its margins and navigation tiles across the workers
before taking the next cell. It uses a quarter of the processors with a minimum of two by default.
Start a new process for each value of `RAYON_NUM_THREADS` to set the worker count
in both the loading and frame pools.

Use `--paced` to give workers the time between ticks at 60 Hz. The
[two measured walks](../../docs/benchmarks/2026-12-28-streamed-walks.md)
show how running at full speed affects waits and how an exact picture can
upload more detail at once than a window.

## Closed rooms

An opaque shell can hide the furniture inside it. Put the walls and the
entry markers in the outer cell. Put one sized `room` inside the place.
Its box covers the whole interior. For a room centred three metres behind
its entrance, the file for the place could contain

```toml
[entities.chamber]
at = [0, 1.5, -3]
room = { size = [8, 3, 6], level = 0 }
parts.table = { at = [0, -0.7, 0], mesh.box.size = [2, 0.1, 1] }
```

Mark **every** gap, including windows, in the map's list of doors. Put
`opening = { size = [2, 2.5] }` on each marker. Its pivot is the bottom
centre of the gap. Width runs along local X, height along local Y. The
rectangle must cover the entire opening. Set `Opening::open` to false
only once an opaque leaf fills it. Changing the flag affects visibility,
leaving the leaf's motion and collision to the game.

Outside a place, name the room in `opening.rooms = ["chamber"]`. A doorway
between two rooms names both. Parent each room's contents to its marker.
Keep walls outside that hierarchy. Use axis-aligned room boxes, permanent
opaque walls and the same layers for walls and contents. Leave the markers
off open roofs, glass walls and walls that turn transparent for the camera.
A sound volume alone never enables clipping.

Each camera follows the openings from its own position. A partial arrival,
a dissolving shell or a view crossing a wall keeps the contents visible.
Shadows still use all their casters. Set `Settings::cull_rooms = false` to
compare pictures.

## Solid walls and hills

On a map, each camera uses large opaque boxes and patches of ground to
test what lies behind them. A rigid model can also supply a smaller box
inside its shell. For example, in `assets.toml` use

```toml
[[model]]
files = ["models/wall.glb"]
blockers = true
```

The [cooker](../assets/Models.md#solid-blockers) can leave a mesh without a box.
The game uses only single-surface shells and ignores glass, cutouts, fading
walls, movers and meshes whose vertices move. The test uses the present
camera and leaves the shadow maps alone. Set `settings.map_occlusion = false`
to compare pictures without it. The room test has its own switch.

## Large stationary models

Use a [model rule](../assets/Models.md#large-models) in `assets.toml`.
For example, a building whose rooms the camera enters can use

```toml
[[model]]
files = ["models/hall.glb"]
pieces = true
```

A stationary, opaque model in a live cell can now draw a different level
for each part of its surface. The cooker also keeps the ordinary model for
moving and animated uses. Leave foliage, cutouts, glass and terrain on their
usual path. Use `halves = true` for more whole-surface levels on an object
seen from outside. Files with authored levels keep those levels.

The renderer prepares the selector during map loading. It reads the geometry
on workers and charges uploads and resident buffers to `stream.kinds.page`.
An incomplete arrival keeps its distant representation. Each material range
shares a geometry buffer of up to 16 MiB, and pieces share vertex data within a page.
The largest meshes also reserve [index lists](../render/Drawing.md#stationary-model-pieces)
in the same budget. They are written on the graphics card and count only towards residency.
CPU queries such as picking can separately request the original triangles.

## Ground and walkers

The map worker prepares [terrain tiles](../land/Tiles.md), plants, grass and
colliders from the same files as the entities. Give a tile and the plants that
need it the same cell. Stamps and clearings may cross the edge. Their file inputs
remain available while their owners are away. Put a moving character on the
ground with `on_ground` as in an ordinary scene.

For streamed navigation, enable the physics feature, keep `Navigation` and
`Physics` in the state, and supply the walker dimensions before opening the map.

```rust
fn settings(settings: &mut Settings) {
    settings.map_navigation = Some(Default::default());
}

fn step(&mut self, step: &mut Step<()>) {
    step.navigate(&mut self.map.world, &mut self.navigation, &mut self.physics);
    step.physics(&mut self.map.world, &mut self.physics);
}
```

Use the same settings for `Navigation::new` if you change the dimensions.
Each grid cell supplies its ground and links in `budget.tiles` batches. Nearby
file geometry covers the margin needed for a walk across the edge. Live changes
and the scenery of places are applied on top. A distant destination gives
`Approaching` while the next stretch of the route comes in. Keep an anchor on
the walker if it should bring cells in on its own.

Saves refer to unchanged collider models and navigation tiles by their file
inputs. Runtime replacements remain in the save. Loading also works before a
cell has finished arriving. Use the same scene files, models and height pictures
when loading a saved state or replaying a recording.

## Inspecting the map

Use `agentengine describe map` for the file format and the available maps.
`agentengine call map` lists live, scheduled and retained cells. Use `all=true`
for the whole index or `cell=0_-1` for one square. Each entry explains what
keeps the cell nearby and shows the next batch, the completion tick, how
much work is installed and the bytes used in the last picture. A far group
can appear in several entries. Use `picture_bytes` for the total.

In `Game::playtest`, call `bot.player(player, &self.map.world)` and
`bot.plan(Bot::visit_cells)` to exercise travel in both directions. The
bot uses movement controls to visit a random connected square and return
along the same route. It skips isolated squares and changes its goal only
when the next square is live. For barriers inside a square, use `bot.follow`
with a path instead. [Multiplayer](../../docs/Multiplayer.md#stream-a-map-for-each-player)
uses one map on each machine.
