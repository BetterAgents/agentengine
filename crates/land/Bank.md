# Stones at the water's edge

This pond has a low inlet on the west, a small rise on the east and a path that reaches
the water. The stones grow in a band either side of the waterline. Try it in a scene.

```toml
[entities.bank]
terrain = { kind = "flat", size = [16, 16], cell = 0.125, rough = 0, stamps = [
  { dig = { radius = 3, depth = 0.7, soft = 2.2, level = -0.4 } },
  { raise = { at = [-4.3, 1], radius = 1.2, height = -0.22 } },
  { raise = { at = [4.2, -0.6], radius = 1.1, height = 0.15 } },
  { path = { points = [[2.5, 6], [3.8, 3], [3.7, 2]], width = 1, soft = 0.4 } }
] }
terrain_look.bank = { level = -0.4, size = [14, 14], damp = 0.18, shore = 0.4 }
terrain_look.shore = { color = "#877257", grain = "sand" }

[entities.stones]
parent = "bank"
scatter.plant = "rock"
scatter.seed = 12
scatter.density = 260
scatter.spacing = 0.5
scatter.size = [0.12, 0.36]
scatter.lean = 0.8
scatter.sink = 0.015
scatter.support = { radius = 0.85, tolerance = 0.09 }
scatter.limits = { paths = 0.4, habitat = { layers = [0, 0, 1, 0, 0], depth = 0.2 } }

[entities.pond]
at = [0, -0.4, 0]
water = { size = [14, 14], kind = "calm", waves = 0.008 }
```

- Match the bank's `level`, `center` and `size` to the water's Y, XZ and size in the world.
  The bank stays at the resting level as waves pass. It works on its own for a dry bed.
- A separate mesh can keep its own surface. Add
  `material.waterline = { level = -0.4, size = [14, 14], damp = 0.18 }` to its entity.
  Change the level on both for a rising pond. In Rust use `bank.waterline()` to share the values
  and `bank.moisture(point)` to ask how wet the spot is. See [surfaces](../game/Surfaces.md#natural-surfaces).
- `dig` sets the shape of the bed and paints the shore. The two `raise` stamps break up
  its edge. Stamp a `path` last so it keeps its material through the shore. The heights
  also feed collision and navigation. For smaller grains add a `height` texture to a layer.
- The five numbers in `habitat.layers` select ground, path, shore, cliff and peak.
  Here they keep stones on the shore and `depth` lets them reach 20 cm into the water.
  A path has a 40 cm margin. To keep a landing clear, use a `clearing` and place its
  stones by hand. Keep `seed`, terrain size and density unchanged while editing one side
  to keep the stones on the other side in place.
- Both terrain and stones are solid, so the stones go on a child entity.
  `support` checks the centre and eight points around the base. Each stone's `size`
  scales the radius. The base tilts with `lean` and lowers until all samples touch or
  enter the ground. More than 9 cm of burial at any point rejects the placement.
  `sink` adds another 1.5 cm after this check. Use `Footprint::on` with a ray query
  for a prop on another object. It rejects hits on a different object under the rim.

For leaf litter and gravel, add the [natural materials](../../kits/material/natural/kit.toml)
and replace the line for `terrain_look.shore` with these lines. The same stamped path
and moisture band now select the pictures.

```toml
terrain_look.ground = "natural-litter"
terrain_look.path = "natural-earth"
terrain_look.shore = "natural-gravel"
terrain_look.cliff = "natural-stone"
```

To expose roots on the steeper parts of the bank, add a child of `bank` with your root
models in `scatter.models`. Try `scatter.limits = { slope = [20, 50], habitat = { layers = [0, 0, 1, 0.5, 0] } }`.
Use `lean = 1` to follow the ground. Set `support.radius` to the size of the base in
the model and `solid = false` for roots that should stay clear of walkers.

For a mesh bed the [mesh tint](../game/Surfaces.md#natural-surfaces) can follow small pebbles
more closely than the vertices of the bank. Choose a rectangle and sample the bed height at
the centre of each pixel. Cast short rays up into the loose rock geometry over the upper
hemisphere with cosine weighting. Put the unblocked fraction in alpha and use RGB for
the colour of sediment that accumulates in those hollows. Use a white outer border and
regenerate the map if stones move. Check it from the other bank with the sun low.
This map belongs only on a mesh with `terrain_look.bank`. A grid uses its own paint.

## Soil on scattered props

Use `scatter.blend = true` for a little of the terrain colour at the feet of rocks and static models.
It samples the layers under each root and darkens the bottom of the mesh. A painted layer keeps
its vertex colours and gets the tint at the root only. This preserves placement, silhouettes and
collisions. It needs a terrain. Moving or swaying props, grass and generated trees keep
their own colours. A visible sheet with [water contact](../game/Water.md#contact-with-rocks-and-falls)
enables this on the land. Give one scatter `blend = false` to keep it clean.

An inferred bank changes the picture only. Set `terrain_look.bank` yourself to share it with habitat
limits, moisture sampling and game rules.

## Joining a model to a terrain

Give both the same `terrain_look` and match their positions and normals along the join.
Give the model a solid matching its geometry if it needs collision. For each layer
`size` sets the repeat in world metres. The pictures project along the major axes of
the normal. An opaque model needs no UVs. Named materials use `tile` for this size.
Set `bank.vertex_paint = true` on a model with red path, green shore and blue cliff
weights. Alpha holds ambient occlusion, from 0 in closed corners to 1 in the open.
Use normalized unsigned bytes in glTF `COLOR_0` to give these values directly.
The model importer converts floating-point colours to sRGB first. For plain vertices
leave the option out. A terrain gets paint from its stamps.

Use `Ground::sample` for a terrain or pass the actual `Standing` to `TerrainLook::sample`
for a model. Include any vertex paint in that hit. `distance` is signed metres to the
nearest face of the water, negative inside. `depth` is vertical metres underwater.
At the edge of a deep pool these can be very different. A bridge deck above it has
zero depth. Supply shelter from nearby objects on a model. A field estimates it from
the rise of the land in four directions at 3 and 10 metres.

The wet rim catches the light. In the first 6.5 cm inside the water, the highlight
softens and fades as the film of water on stone meets the pool. The bank gives
the surface this response even if the scene omits the water sheet.
