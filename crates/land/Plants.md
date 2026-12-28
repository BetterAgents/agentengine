# Trees, bushes, ferns, sedges, grass and wind

Try this in a scene. A broad strip of damp ground crosses a path. Sedges grow along
the strip and ferns mix into the grass on either side. The bank sets the dampness.
Add a separate `water` entity when a water surface should be visible.

```toml
[entities.field]
terrain = { kind = "flat", size = [24, 24], cell = 0.25, rough = 0, stamps = [
  { path = { points = [[-12, 0], [12, 0]], width = 2, soft = 0.6 } }
] }
terrain_look.bank = { level = 0, center = [-2, 0], size = [3, 24], damp = 1, shore = 1.2 }
wind = { toward = 75, strength = 0.35, gusts = 0.7 }
grass.height = 0.32
grass.density = 120
grass.distance = 35
grass.dry = 0.45
grass.blade = {}
grass.limits = { clumps = 0.45, clump_width = 3, habitat = { moisture = [1, 0.2] } }

[entities.sedges]
parent = "field"
scatter.plant = "sedge"
scatter.density = 210
scatter.spacing = 0.42
scatter.seed = 7
scatter.limits = { habitat = { moisture = [0, 1], depth = 0.05 } }

[entities.ferns]
parent = "field"
scatter.plant = "fern"
scatter.density = 24
scatter.spacing = 0.75
scatter.seed = 19
scatter.ages = 0.6
scatter.size = [0.55, 1.3]
scatter.limits = { clumps = 0.9, clump_width = 4, habitat = { moisture = [0.6, 1] } }
```

## Where it grows

- `density` counts blades per square metre for grass and plants per 100 square metres
  for scatter. Each species has its own seed. A local change to a path keeps distant
  plants in place. `clearing` leaves a gap, including in the middle of a clump.
- `limits.habitat.layers` sets the density on ground, path, shore, cliff and peak in
  that order. Its default is `[1, 0, 1, 0, 0]`. The terrain's material weights mix
  the five numbers. With a habitat, `limits.paths` keeps a margin around paths only.
  Set it to 0 and raise the second layer weight for short grass on a worn trail.
- `moisture` and `shelter` multiply density by two more factors. Each pair gives the
  values for the two extremes, with a continuous change between them. The first pair
  goes from dry to fully wet and the second from open ground to a deep hollow.
  `facing = 90` favours slopes facing east. Flat places suit every direction.
  `depth` allows a root that many metres under water, 0 by default.
- On a terrain `ground.sample(at, &look)` returns the same inputs for code.
  On arbitrary geometry pass the hit and your own shelter, including canopy cover,
  to `look.sample(hit, shelter)`, then call `habitat.density(&sample)`.
  The result is the share before clumps, limits, clearings and spacing.
- A habitat uses up to four grass samples per metre on each axis, capped at
  1024 × 1024. Each has a byte of density and, on a terrain with a bank, a byte
  of moisture. Wet grass keeps more of its fresh colour. Without a habitat the
  mask keeps one byte per sample and the usual spacing of about one metre.

## Light and movement

`grass.blade = {}` uses gradual thinning, gusts that cross neighbouring tiles, and
lighting along the curve. Tune `through`, `root_shade`, `shine` and `stiffness` from
0 to 1. Stiffness 1 holds the grass still in the wind. Nearby figures and moving
bodies can still part it. Grass receives shadows. It casts none. Try `grass.blade.tufts = 0.9` to bring nearby roots
together while keeping the same blade budget. The final position controls the height and
habitat test. With 0 every root stands on its own. Flowers keep their spacing.

Ferns and sedges are soft, with four shapes each and two simpler levels for
the distance. Use `scatter.sway` for how much they bend and `scatter.through`
for how much light passes through them. Turn off `scatter.shadow` for dense
low plants if their shadows cost too much. `wind.gust(at, seconds)` gives the
broad wave for effects in code. Multiply by `wind.strength` and `wind.direction()`.

An explicit `material` on an entity with `scatter.models` replaces all the materials of the models.
For cutouts use `material.through` and for wind use a separate `sway` component as on a mesh.

On a textured mesh use `material.cut = 0.5` and `material.through = 0.4`.
For a model with its own leaf cutouts use `sway.through = 0.4` on the mesh
entity to keep the pictures in the file. See [Surfaces](../game/Surfaces.md).

Omit `blade`, `habitat`, `ages` and `through` for the original controls.

## Trees and bushes up close

On a terrain, or on a child of it, one line grows broadleaf trees with exposed roots,
forking trunks and clusters of leaves. Give a second child the bushes.

```toml
[entities.trees]
parent = "field"
scatter = { plant = "tree", natural = true, seed = 39, density = 7, spacing = 3 }

[entities.bushes]
parent = "field"
scatter = { plant = "bush", natural = true, seed = 51, density = 14, spacing = 1.2 }
```

To turn this on for all generated trees and bushes, set `sky.foliage = true` and omit
`natural`. An explicit `scatter.natural` wins in either direction. Other species, models
and prefabs keep their own shapes. The choice changes no placement, collision or path.
Where the ground slopes, the base follows its tangent plane. The roots can still show
beside a sharp drop. Use `scatter.limits.slope` to keep trees away from cliffs.

- `seed` picks both the places and four shared shapes. A path edit moves only the trees
  it affects. Keep the seed to try different colours. `color` sets the inner leaves and
  `tops` the sunlit ones. `through` defaults to 0.35. Zero stops the backlight.
- Close up, the cutout follows the curl of each shoot. Two simpler levels and a far
  version keep the main branches and outer sprays. The camera and each shadow map
  choose independently. At the near edge of the plant's bounding sphere, trees switch
  below 108, 39 and 12 pixels per local metre. Bushes switch below 235, 85 and 27.
  Try `sky.smoothing = "best"` for thin leaves.
- The picture and shadows use the same tick time, including the fraction between ticks.
  `wind.toward`, `strength` and `gusts` move the canopy. `scatter.sway = 0` holds it
  still. Only a positive `scatter.distance` makes a plant shrink as the eye moves away.
  Time, wind and the eye never grow new meshes.
