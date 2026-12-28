# One curve for a channel and its boardwalk

Use `path` for a fixed-width trail. A `road` takes a full width in metres at each XZ point.
Its bends guide terrain, planting, posts and a separate raised deck. This example cuts a
channel into flat land and puts still water 20 cm below the dry ground.

```toml
[entities.land]
terrain = { kind = "flat", size = [24, 32], cell = 0.125, rough = 0, stamps = [
  { road = { points = [[-2, 12], [1, 6], [-1, 0], [1, -6], [-2, -12]], widths = [1.5, 2.5, 3, 2, 1.5], soft = 0.8, depth = 0.55, paint = "shore" } }
] }
terrain_look.bank = { level = -0.2, size = [20, 30], damp = 0.16, shore = 0.2 }

[entities.water]
at = [0, -0.2, 0]
water = { size = [20, 30], kind = "calm", waves = 0.008 }
```

The terrain's heights also feed collision and navigation. The channel follows the smoothed
ground height under the centreline. On uneven land, check where it crosses the water level.
For a dry trail leave out the water and bank, omit `paint` and try `depth = 0.04`.
`soft` controls the shoulder on either side. The paint edge is deliberately irregular.

## Place the posts and keep the walk clear

The Rust example takes the `Terrain` read from the scene. Use `agentengine_game::land` in a
game. All XZ coordinates are local to the stamp. Transform them with it when it moves.

```rust
use agentengine_game::land::{PathStrip, Stamp, Terrain};
use agentengine_game::prelude::{Result, Vec2};

fn boardwalk(land: &Terrain, stones: &mut Vec<Vec2>) -> Result<Option<(PathStrip, Vec<Vec2>)>> {
    let Some(Stamp::Road(road)) = land.stamps.first() else { return Ok(None) };
    let line = road.line()?;
    let mut posts = Vec::new();
    let mut along = 0.;
    while along <= line.length() {
        let p = line.at(along);
        let side = f64::from(p.width) * 0.5 - 0.08;
        posts.extend([p.offset(-side), p.offset(side)]);
        along += 1.5;
    }
    stones.retain(|&at| line.nearest(at).clearance() >= 0.4);
    let deck = line.strip(|_| 0.25)?;
    Ok(Some((deck, posts)))
}
```

Use `line.at(m).tangent` to face along the walk. Positive offset goes to the right.
`nearest` gives the distance along the walk, the unsigned distance to its centreline
and the signed lateral offset. `clearance()` subtracts half the local width from the
unsigned distance. It gives round ends. Include a prop's radius in the margin. On
a rapid taper, use a larger margin to cover nearby wider sections.

## Steer the current

For a stream, set `water.kind = "stream"` and put `water_optics = {}` on the water
for matching ripples. Add the returned `WaterFlow` to that entity. This example
uses the land at the origin. On moved land transform the points and directions
to world space first. The sheet stays level.

```rust
use agentengine_game::{WaterCurrent, WaterFlow, land::PathLine, math::real};

fn currents(line: &PathLine) -> WaterFlow {
    let mut flow = WaterFlow::default();
    let spacing = line.length() / 7.;
    for i in 0..8 {
        let p = line.at(f64::from(i) * spacing);
        let heading = real::atan2f(p.tangent.x, -p.tangent.y).to_degrees();
        flow.currents.push(WaterCurrent {
            at: p.at,
            radius: (spacing as f32 * 1.4).max(p.width).max(0.01),
            flow: [0.35, heading],
            turbulence: 0.1,
        });
    }
    flow
}
```

## Draw and collide with the same strip

`strip` takes one height per section. Use the returned `positions` and upward
`triangles` for both a mesh and its solid. `uv` gives metres across (U, signed)
and along (V) the walk. Divide each coordinate by its tile size. A triangle mesh
needs a separate entity from the terrain. Making the strip alone adds nothing to
the scene. The deck has square ends and no sides. For a raised crossing sample
the actual deck hit separately from the bed, as in [banks](Bank.md).

With physics enabled, the collider can take the strip directly.

```rust
use agentengine_game::land::PathStrip;
use agentengine_game::physics::{Collider, Shape};

fn deck_collider(deck: &PathStrip) -> Collider {
    Collider::from(Shape::Mesh {
        points: deck.positions.clone(),
        triangles: deck.triangles.clone(),
    })
}
```

For a model made offline, export those same vertices and faces to a GLB with its
UVs and normals. Put the model and the collider at the same transform.

## Limits

- The centreline uses the same Catmull–Rom interpolation as `path`, sampled by
  dividing each control span into one segment per 25 cm of straight-line distance,
  rounded up. Width changes linearly with travelled distance between control points.
  The result is independent of terrain cell size. Use cells fine enough to resolve the width.
- Keep adjacent points at least 1 mm apart. Split very long courses into reaches
  of at most 8192 segments each. Prepare the line once and reuse it.
- An exact tie at a crossing takes the earlier segment. The terrain has one height
  per location. For stacked crossings use separate solids. A sharp bend where a
  deck face flips returns a fault. Open the bend or narrow the deck there. Distant
  sections can still overlap, so check self-intersections when laying out the points.
