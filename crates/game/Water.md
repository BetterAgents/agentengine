# Clear water

Put `water_optics = {}` on an entity that already has [water](Surfaces.md#water). Without contact, removing the
component restores the cheaper shader. Both draw the waves that [`step.water`](src/game.rs) samples.

```toml
[entities.pool]
at = [0, 0, 0]
water = { size = [8, 16], kind = "stream", waves = 0.008, flow = [0.3, 180], clear = 1.4, foam = 0.045, mirror = true }
water_optics = { half_distance = [0.85, 1.5, 1.25], scatter = "#34544c" }
```

Start with a bed of solid geometry. The shader can see what the camera sees before water, glass and particles.
It bends the ray at the surface and searches the depth picture for a plausible hit. It uses the original pixel
where that search leaves the picture, reaches a foreground object or cannot resolve an edge. `bend = 1` uses
the air to water ratio of 0.75. Try `bend = 0` to see whether a problem is refraction or the bed itself.
Viewed from above, a ray that skims past a shallow object can continue to the deeper bed. This helps keep a
single outline on thin objects. The camera only records the nearest solid per pixel. Where the bed is hidden
or the ray goes off screen, some pixels can still stay in their original place.

Each metre travelled in water counts, including the slant. After `water.clear` metres half the light from the
bed remains. Set `half_distance` for separate red, green and blue distances in metres. Longer means clearer.
For tea-coloured water try `[1.4, 0.68, 0.3]`. `scatter` tints light scattered towards the eye, independently
of those distances. Leave it out to use `water.shallow` and `water.color`. Looking along the surface reflects
more and lets less through than looking straight down. Looking up from below the sheet can give total internal
reflection. This shader only affects rays that reach the sheet.

On a sunlit bed, try `water_optics.caustics = 0.4` for moving bands of light. The value goes from 0 (off) to 1.
They follow the large waves and the same moving ripples that bend the reflection. Even waves six millimetres
high can focus sunlight. The effect fades in the bed's shadow, near the shoreline, in cloudy water and with
depth. Use shadows for a crossing that shelters the water. The shader estimates the bed normal from depth,
so it fades the bands on broken silhouettes. It cannot tell which part of the bed's colour came from a lamp.

## Check a picture

Change `water_optics.view` on one sheet. Lock exposure and disable glow when comparing values. The camera still
applies its tone curve. Return to `"surface"` for the usual picture.

| View | What the water shows |
| --- | --- |
| `transmission` | Red, green and blue light left after absorption, reflection and foam |
| `refraction` | White for a reliable bent ray, black for the original pixel |
| `hit` | White where the screen trace found geometry |
| `confidence` | How much of the screen hit is used, from black to white |
| `reflection` | Reflected light before its share is taken |
| `fallback` | The surroundings used on a miss, including the live mirror if present |
| `planar` | Only the live mirror, black where nothing was drawn |
| `caustics` | Amber where light concentrates on the bed, blue where it spreads, black for no change |

With `water.mirror = true`, a hit fades towards the surroundings as it approaches a screen edge. The trace can
only see objects in the picture. To check motion, turn until a reflected object leaves the picture, then turn
back and compare `confidence` and `reflection`.

## A live mirror

When the top of a building leaves the picture but its reflection ought to stay, give **one** sheet an extra
camera. Here a second pool, 20 metres east of the first, gets the extra view. To change the first pool
instead, replace both inline tables with the dotted fields below.

```toml
[entities.basin]
at = [20, 0, 0]
water.size = [8, 16]
water.waves = 0.006
water.mirror = false
water_optics.half_distance = [0.85, 1.5, 1.25]
water_optics.planar = { size = 384, distance = 60 }
```

This draws the solids in front of a reflected camera. Its near plane lies on the water. The empty places show
the usual sky. The first eligible sheet intersecting the main view takes the camera. A view below the surface,
a portrait or another sheet gets the ordinary fallback. `layers` limits the camera to a subset of the main
view's layer bits. The sun shares the current picture's shadow maps within their coverage. Lamps, transparent
surfaces, particles and the final colour grade are omitted. Brightness is limited to the range of the RGBA8
target. Waves distort the picture with an estimated reflection distance. It works best on nearly level water.

Set `water.mirror = true` too for detailed screen hits over this picture. Compare the two in motion. Omit
`planar` to drop the extra draw. It runs every eligible picture, even if something hides the sheet. No previous
image is carried across a cut. The longer side takes 64 to 1024 pixels. Shorten `distance` first on a heavy
scene, since reducing `size` alone leaves geometry to draw. Check `call drawn` for the mirror's own counts and
`call pace` for the whole frame. An empty `planar = {}` uses 384 pixels and 60 metres.

Put `no_reflection = {}` on a mesh, figure, terrain, grass, scatter or parent to omit it from this extra camera.
Try small ground cover, or pebbles among larger stones. Keep the shapes that meet the water and those
that block the sky. The first camera and its shadows are unchanged. Screen hits can still see them.

Give adjacent terrain a [bank](../land/Bank.md) and a model that keeps its own texture a
[material.waterline](Surfaces.md#natural-surfaces). Match the same level and footprint on each.
They shade the shore, even if you hide the water to inspect the bottom. They do not follow waves,
cut holes in the ground. Who has an `agile` beside its character swims in each sheet, down to `water.depth` if it has
one: `agentengine recipes swim-and-dive`. Bounds are axis-aligned rectangles.

## Contact with rocks and falls

Use `sky.water_contact = true` to derive the shore on all visible sheets. On one entity `water.contact`
takes precedence, including `false`. Two levels can make a fall on their own.

```toml
[entities.feed]
at = [-16, 1, -3]
water = { contact = true, kind = "stream", size = [2, 6], flow = [1.2, 180] }

[entities.catch]
at = [-16, 0, 3]
water = { contact = true, kind = "stream", size = [5, 6], flow = [0.4, 180] }
```

Run `agentengine call contacts` to see the levels, damp heights, foam depths, caustics, map sizes
and falls with their landing points and sounds. The ordinary `water` and `water_optics` values
in the scene stay as written. With contact on, the picture uses these choices.

- A sheet without `water_optics` gets clear water with caustics of 0.32 on a stream and 0 otherwise.
  Give it `water_optics = {}` for the standard clear water settings. `water.foam` controls the depth
  of the edge in metres. The cover is strongest upstream. Zero removes automatic foam on that sheet.
- The renderer cuts static opaque meshes and terrain triangles at the resting level, inside the actual
  rectangle or ellipse. A deck above water makes no foam. The resulting map turns the ripples around
  obstacles and collects bubbles on the upstream side. It has about 32 samples per metre, at most
  768 on either axis. A sheet with no sections or incoming falls needs no map. Local `water_flow`
  currents take precedence. Use those when the game itself needs to carry a swimmer around a rock.
  The map, spray and falling sheets are optical. They never change `step.water`, collisions or saves.
- Lit solid pieces crossing the water get a damp band 12 to 26 cm high, wider near a plunge.
  A piece uses the level nearest its centre and a rectangular wet region. An authored `material.waterline`
  wins. To keep a named material dry, use `reset = ["waterline"]` on the material. A terrain without
  `terrain_look.bank` or `shore_to` uses the largest overlapping axis-aligned rectangular sheet as its bank.
  Opaque model parts keep their texture transforms, roughness, metal and occlusion maps.
  Static scattered rocks and models get the same damp band and a little soil colour at their feet.
  [`scatter.blend`](../land/Bank.md#soil-on-scattered-props) overrides this, even on dry ground.
- Use two aligned rectangular sheets, both with contact on. Give them a common edge at least 8 cm
  wide and a step of at least 12 cm. The upper current must point across that edge, within about
  63 degrees of straight ahead and with at least 0.06 m/s towards the lower sheet. The shared width,
  flow at its midpoint and height determine the arc and the spray. Terrain behind the lip cuts off dry strands.
  The widest outlet on each upper sheet plays a spatial `water` loop at the landing. A `sound`
  component on either sheet takes its place. If terrain blocks the whole outlet, neither the fall nor
  its sound starts. Use `contact = false` to leave a sheet separate.

The map is cached across pictures. Changing a sheet's footprint, level, flow or outlet, moving, adding,
removing or hiding a solid, or changing its mesh, terrain heights or scatter can rebuild it. The picture
clock moves the waves, surface ripples, caustics, foam, falling strands, drops and mist. It also sets the
age of recorded splashes. The camera controls wave detail, refraction and reflection, and faces the spray
toward the eye. Nothing advances by counting pictures.

## Currents and splashes

On the same entity, `water_flow` adds up to eight local currents. Their centres are world X and Z in metres.
Each blends its speed and heading into the previous flow, with full weight at its centre and zero at its radius.
Heading is degrees clockwise from north (−Z). A speed of zero makes a quiet patch. Turbulence from 0 to 1 adds
small ripples and foam. A still pond can use `waves = 0`, `foam = 0` and no current.

```toml
[entities.pool.water_flow]
currents = [
    { at = [0.1, -3], radius = 2, flow = [0.65, 145], turbulence = 0.5 },
    { at = [0.8, 1], radius = 1.2, flow = [0, 0] },
]
```

`step.water(world, at)` gives this local velocity even without graphics. Waves and buoyancy still follow
`water`. The picture of the currents and impacts needs `water_optics` or contact. Once per impact, in the step that found it,

```rust
if let Some(point) = step.water(world, at)
    && let Some(flow) = world.get_mut::<agentengine_game::WaterFlow>(point.entity)
{
    flow.splash(at, step.time, 0.65);
}
```

Strength goes from 0 to 1. The last four impacts travel with the current and disappear within 1.6 seconds.
They are saved with the water so a replay or camera cut can show the same ripples.

Run `agentengine turn -- cargo test -p agentengine-game --lib water::` for the headless pool and flow checks.
Set `AGENTENGINE_WATER_PICTURES` to an existing empty folder to keep the small pictures.
