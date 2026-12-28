# Maps

A map keeps ordinary scenes around one or more moving entities. Write this example in `maps/fields.toml`.

```toml
cell = 256
near = 384
ahead = 45
always = ["base"]
cells = "fields/*"

[places.loft]
scene = "loft"
doors = ["ladder"]

[budget]
entities = 512
colliders = 256
tiles = 32
```

Put `anchor = {}` on the player in `scenes/base.toml`. A map loads its `always` scenes immediately.
Each anchor keeps the cells within `near` metres, measured horizontally from the nearest point of the
cell. They leave when every anchor is more than another 64 metres away. A place uses the distance to
its nearest door. Give the entity `ladder` a transform where the entrance is, even if it belongs to a
cell that can leave. Its file gives the place of the door while the cell is away.

For `cells = "fields/*"`, `scenes/fields/3_-2.toml` covers X from 768 to 1024 and Z from -512 to -256,
including the lower edges. Use world coordinates in the file. Cells must fit within 8 km of the origin
on each axis. Gaps are fine. A place such as `scenes/loft.toml` needs no grid address. Its scene can be
at the entrance or elsewhere. Each scene and each entity name belongs to one cell in a map.

## Steps

```rust
let mut map = scenes.map(&types, "fields")?;
let cell = Cell::Grid(3, -2);
let ready = map.hold(cell.clone())?;
for tick in 0..=ready.0 {
    for event in map.step(Tick(tick))? {
        // Event::Came { cell, ticks_away } or Event::Left { cell, tick }
    }
}
map.release(&cell)?;
```

- Step once per tick. A decision at tick T schedules the first arrival work at T + `ahead` or the next
  available tick. A departure can begin at T. Each step takes at most the counts in `budget`, shared
  by all cells. The example gives the defaults. Each scene has one extra entity for its origin.
- New arrivals reserve work nearest to an anchor first, breaking ties by cell, before new departures.
  A cell with tiles starts when at least one of its tiles fits. Previously promised batches stay put.
  The step applies batches due together in coordinate order.
- `pending()` lists all scheduled batches in tick and coordinate order. A worker resolves the entities
  in advance. The step waits for any unfinished work when due. `step_with` also reports the batches.
  Supply extra work with `set_work` before requesting the cell. Its counts replace the inferred count
  of `solid` and `collider` entities and the default of zero tiles. Counts requiring more than a million
  ticks for one cell are rejected before allocation.
- Read the live entities in `map.world`. A large arrival can be partly present. `is_live` changes and
  the event fires when the last batch finishes. The first arrival gives zero ticks away. The game
  decides what an absence means.
- Each `hold` needs a `release`. The promised tick includes all batches, even a departure already in
  progress. A change of mind leaves booked work in place. Hold a destination before teleporting.
- Moving a grid entity to another cell moves its parts too. A moving anchor, a part marked
  `stays = true`, or a holder outside the map keeps the whole attachment tree present.
  Cross-cell references in files name an entity and need an `Option<Entity>` so they can read
  `None` while it is away. A return restores the same handle. A despawn is permanent.

## Copies, saves and edits

Keep the `Map` in reflected state. A copy shares the index, outstanding jobs and unchanged originals.
For a load, give the reader both `Arc<Scenes>` and `Arc<Types>`. Saves include the map name, the hash
of its inputs, reserved work and the differences from the files. A different map hash is a fault.
Ordinary entities spawned by the game are saved in full.

`Scenes::check` checks map names, links, doors and overlapping cells. `scenes.reload_map(&mut map, &edits)`
keeps the last good state on failure. Edit the map too when deliberately removing a scene.
A changed field in a file wins over an edit to that same field. Other game changes survive even in
a cell that is away. A change of membership or budget can reschedule unfinished work.

## Preparing a cell

`map.prepare_cells(|files, cell| ...)` installs a pure function that returns
`Result<Arc<T>>`. The cell job prepares the entities and this extra data together.
`files.world([cell])` gives the file versions with the same handles they will have
at installation. Include neighbouring cells for operations that need their edges.
`files.margin` can select just the owners of stamps and their parents. A live entity
or a permanent removal takes precedence over its entry in the margin.

Before the first hold or step, `map.work(cell)` gives the collider count from the
file. Use `map.set_work(cell.clone(), colliders, tiles)` to add an exact tile count.
With the indexed count a collider shares its entity's tick. `map.installed(cell)`
reports the prefix that belongs to this tick. `map.prepared::<T>()` includes a cell
from its first arrival batch until its last departure batch. No result is published
early. After restoring a save or accepting new files, attach the worker again.
The game loop handles this for terrain, physics and navigation.
