# Terrain in tiles

Each tile is an ordinary terrain entity with `terrain_tile` beside it. These two meet at X = 0.

```toml
[entities.west]
at = [-125, -12, 125]
terrain = { size = [250, 250], cell = 1, height = 24, seed = 31 }
terrain_tile = {}

[entities.east]
at = [125, -12, 125]
terrain = { size = [250, 250], cell = 1, height = 24, seed = 31 }
terrain_tile = {}

[entities.mound]
at = [0, 0, 110]
stamp.raise = { radius = 6, height = 2 }
```

## The grid

- `terrain_tile.origin` is world XZ at the north-west corner of tile (0, 0). It defaults to `[0, 0]`.
  A tile's centre is `origin + (index + 0.5) * size` on each axis. Use signed indices, the same Y,
  no turn and unit scale, including on parents. For a 4 km square use indices −8 through 7 on each axis.
- Give neighbours the same `origin`, `size`, `cell`, `seed` and landform settings. At 250 m and `cell = 1`
  the usual rounding to groups of 32 gives 256 cells per side. The limit stays at 2048 cells per side
  of **one** field. A tile needs one extra height beyond each edge for slopes.
- The landform uses a fixed height scale across the grid. Islands have no falloff at tile edges.
  `flat` levels a circle around the grid origin. Leave `rim` at zero and use stamps at the outside of the map.
  For a shared height picture, pixel (0, 0) is at the origin. Each step to the east or south advances one
  pixel. The last pixel continues past the edge of the picture.
- Inline `terrain.stamps` stay relative to their tile. The lists apply in increasing world Z then X,
  each in its written order. Next come anonymous stamps ordered by content hash, then named `stamp`
  entities in name order. Use names to control the order. A road's grade, an automatic `flatten`
  height and a `dig` waterline sample earlier changes on both sides of an edge.

## Preparing a cell

Clone the same `Store` for a worker. Pass `store.prepare_for(&world, &around, &entities)` the entities
of the cell, including terrain, scatter and grass children. Include their floors. The snapshot supplies
all stamps and clearings that can reach the cell, including the owners of neighbouring inline stamps
and any earlier changes along the length of a road. Those neighbours need no field or plants of their
own in the job. Use `store.prepare(&world, &around)` to build everything in the snapshot.

Both methods return a `Prepared` with `grounds`, `things` and `covers`, or a `Fault`. Later calls to
`grounds`, `things` and `cover` reuse matching results across clones. Each cache holds at most 128 entries
and 48 MiB of buffers. References already in use survive eviction. Keep world edits in the components
and prepare again after changes. `Field::stamp` edits a single local grid.

`Field::spot` follows the collision triangles. `Field::surface` interpolates the stamped corner normals.
Read `corner_normal(column, row)` and `pattern(column, row)` for the shared normal and world XZ in metres.
For local pattern coordinates add `tile_center()` when present. The heights and paint arrays use their
usual row order and contain only the corners of this tile.
