# agentengine-land

Terrain from a few numbers, what grows on it, decals, and `Noise` for a land of your own: components, and the heights and
places that they stand for. No graphics card, no clock. The same numbers give the same land on every computer.
`agentengine-game` draws all of it and gives it to the physics.

```rust
use agentengine_core::{Vec2, Vec3};
use agentengine_land::*;

let land = Terrain { kind: Landform::Hills, size: Vec2::splat(200.), height: 30., seed: 7, ..Terrain::default() };
let mut field = Field::new(&land, None).unwrap();
let bed = Stamp::Dig { at: Vec2::new(40., 0.), radius: 20., depth: 3., soft: 8., level: None };
field.stamp(&[Placed::still(bed)]);
let spot = field.spot(12.5, -30.).unwrap(); // Metres from the middle.
println!("{} m high, {} degrees steep", spot.height, spot.slope());
assert!(field.height(500., 0.).is_none());
```

| Component | |
| --- | --- |
| `terrain` | `kind` of land or a `picture` of heights, `size`, `cell`, `height`, `width` from hill to hill, `rough`, `seed`, a level middle `flat`, a `rim`, and `stamps` |
| [`terrain_tile`](Tiles.md) | Adds a shared world grid to a terrain. Neighbours agree on heights, paint, normals and pattern coordinates |
| `stamp` | One change from its entity on: `raise`, `dig`, `flatten`, `path`, `paint`, [`road` with changing width](Road.md). It moves and turns with it |
| `terrain_look` | A `theme`, or colors, patterns and pictures of `ground`, `path`, `shore`, `cliff`, `peak`; where cliffs begin; `faceted` for the look of paper |
| `scatter` | A `plant` made in code, `models` or `prefabs`, with `density`, `spacing`, `size`, `limits`. Solid if it is a tree, a rock or a model. A `look` beside it gives models other colors, such as those of autumn |
| `grass` | Blades and flowers in `density` for each square metre |
| `clearing`, `wind` | Where nothing grows, and how all of it moves |
| `on_ground` | The entity stands on the terrain below it |
| `decal` | A sign or a picture on whatever is there |

## Rules

- **What is drawn is what is solid.** A field has heights at the corners of a grid and two triangles between four of
  them, split from the south-west to the north-east as in the physics. From afar the picture leaves out corners that
  move nothing by more than a pixel or so.
- **Stamps work in their order,** those of the terrain before those of entities. `dig` finds the lowest place around
  it and stays below that, so water at the level of its edge does not run out. A hill beside it slides down to it.
- **Limits come before numbers.** `density` is how many there would be if every place were good. `limits` take away
  those on slopes, on paths, beside a clump and at other heights, and `spacing` the ones that stand too close.
- **A plant belongs to its ground.** The ground of a `scatter` or of `grass` is the terrain, plane or box of its own
  entity, of the one that carries it, or the terrain below it. With `radius` or `area` it needs none.
- **Prefabs are planted once,** when the land or the scatter is new or has changed. One that the game removes does not
  come back. All others are no entities: they are one shape for the physics and one draw for the picture.
- **Bodies are put on the ground once,** all else with `on_ground` stays there when the land changes.
- Clones of `Store` share a bounded cache of fields and growth. A worker can call `prepare` or `prepare_for`
  on a snapshot. Moving a stamp changes the inputs of the fields it reaches.

## A bank across terrain and models

Put the same `terrain_look` on the terrain and an adjoining opaque mesh. Their patterns then use world metres.

```toml
terrain_look.bank = { level = 2, damp = 0.3, shore = 0.9, center = [-4, 0], size = [8, 16] }
terrain_look.shore = { color = "#8d7252", grain = "earth" }
```

`level` is the water's world Y at rest. The water ends at half the `size` on either side of `center` along X and Z.
Leave out `size` for an endless plane. Moisture fades over `damp` metres and the shore material over `shore`.
With a bank, `peaks_from` is world Y and `shore_to` is ignored. A layer can name a material with `height`
(white is high), `normal_strength`, `orm` (red occlusion, green roughness) and `wet`. These change no collision.
For a painted model, `terrain_look.bank.vertex_paint = true` reads path, shore and cliff from vertex RGB.
An explicit mesh `material`, `sway`, glass and cutouts keep their own look. Omit `bank` for ordinary terrain.

`Ground::sample(at, &look)` samples that terrain, including its outer corners. Beyond them it returns `None`.
`TerrainLook::sample(hit, shelter)` takes a `Standing` on any surface in the world. Pass the actual hit so
a bridge stays dry over a wet bed. [Ferns, sedges, wind and grass](Plants.md) use the same weights.
For large props, `scatter.support = { radius = 0.5, tolerance = 0.08 }` checks the rim against the tilted base
before `sink`. `Footprint::on` does the same for a hit on any surface and leaves out places over two entities.
Try [stones at the water's edge](Bank.md) for a pond with an inlet and a path.

## Decals

`play(world, look, at, normal, size, tick)` makes one that goes by itself, at most 400 in a world, and `sweep` takes
away what has faded. `Decal::named` has scorch, hole, footprint, puddle, splat, shadow, target, ring, cursor, cone,
arrow and cross. A decal looks along -Y of its entity, and its top is at -Z. High grass hides thin lines: give such a
sign `angle = 90` and a wider `width`.

## Speed

| Apple M5 Pro, graphics card for one picture, 1920 x 1080 and 2560 x 1440 | |
| --- | --- |
| a figure on a plane | 1.8 ms, 3.1 ms |
| on hills of 320 m | 2.9 ms, 4.8 ms |
| and 1,700 trees, bushes and stones | 3.3 ms, 5.3 ms |
| and a meadow with flowers | 4.3 ms, 6.3 ms |
| and 400 decals | 4.8 ms, 7.0 ms |
| a square kilometre with 14,000 trees, bushes and stones, and a meadow | 4.6 ms, 6.7 ms |

The earlier 1 m grid test used 0.4 GB for 1 km² and 40 MB per save. It took 0.7 s to build and 0.02 ms per step.
[Navigation alone](../../docs/benchmarks/2026-12-28-streamed-walks.md) takes 118–126 MB per km² on rolling ground.

## Limits

- Land is a list of heights: no caves, no overhangs. A cave is a model, or ground of [`blocks`](../game/Blocks.md) to dig. `grid::Told` and `Heard` bring its changes to another computer.
- At most 2048 cells along a side, 200,000 things of one scatter, 1000 prefabs of one scatter.
- `dig` and the `shore` make the bed of a lake, and the component `water` of `agentengine-game` fills it.
- The cell limit applies to each field. For 4 km use 16 [tiles](Tiles.md) of 250 m along each side, all with
  `terrain_tile = {}`, the same terrain settings and centres at `(index + 0.5) * 250` along X and Z.
