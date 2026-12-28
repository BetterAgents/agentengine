# How do I catch stones that hover over the ground?

<!-- world: space -->
<!-- words: footing, support, placement, floating, gaps, rocks, gravel, mesh, GLB, surface, terrain, sinking, map, bake, mesh_tint, bank_tint, contact shadow, occlusion -->

Check the visible ground after reducing the triangles of a model. A smooth collider can give a different
height. In this example the left stone enters the bank. The right one is 3 cm above it.

```toml
[entities.bank]
at = [0, 1.9, 14]
mesh.box.size = [6, 0.2, 4]
material.color = "#745843"

[entities.rock-west]
at = [-0.55, 2.1, 14]
mesh.box.size = [0.78, 0.29, 0.52]
material.color = "#887f72"

[entities.rock-east]
at = [0.55, 2.18, 14]
mesh.box.size = [0.6, 0.3, 0.58]
material.color = "#666869"

[entities.nearby]
at = [0, 2.26, 16.3]
transform.rotation = [-5, 0, 0]
camera.priority = 25
```

Ask from a game folder. For either measurement, you can add `--no-gpu` after `run` on a machine
without a graphics card.

```sh
agentengine run 'step 2; expect world/rock-east/transform/position/y == 2.18 --within 0.001; call footing pieces=["rock-*"] ground=["bank"]'
```

`crossing` should be 1 and `above` should be 1. Read `worst` for the nearest vertex of each hovering
piece and its gap in metres. Seat the right stone and look along the bank again.

```sh
agentengine run "step 2; set world/rock-east/transform/position/y 2.13; step 2; expect world/rock-east/transform/position/y == 2.13 --within 0.001; shot"
```

Use entity names or a prefix with a final `*`. Give up to 64 entries in each list. The selected pieces
can have up to 500,000 source vertices. Their triangles join at shared world points rounded to 0.1 mm,
even across file boundaries. A model with many loose parts can therefore return many results.

Each ray takes the highest named ground within `reach` above or below a vertex. Use a still, opaque ground
mesh or terrain. Exclude shelves, roofs and unrelated props. Start with `reach=1`, `tolerance=0.002` and
`most=10` for ten examples. A piece crosses when a sample is within tolerance or the heights straddle zero.
Otherwise missing ground makes the result `unknown`. With complete hits, all samples on the same side give
`above` or `below`. These are vertex samples. They can miss a ridge between samples and do not test physical
stability. Inspect the contact in the game, especially under wind or animation.

## Bake a contact map

After seating the stones, try a small area at the player's feet. This reads the highest
selected ground at each texel and the space taken up by the selected pieces. It estimates
how much of the sky is hidden by nearby surfaces in twelve directions. It runs without a
window or GPU. No geometry, collision, materials or light settings change.

```sh
agentengine run 'step 2; set world/rock-east/transform/position/y 2.13; step 1; expect world/rock-east/transform/position/y == 2.13 --within 0.001; call bank_tint pieces=["rock-*"] ground=["bank"] center=[0,14] size=[6,4] pixels=[768,512] reach=0.16 stain=0.35'
```

Look at `.x/maps/tint-bank.png`. The same `name` (default `bank`) replaces **only the preview**.
View alpha for ambient cover. RGB stays white unless you ask for `stain` from 0 to 1, which can
darken the pigment where fine grains collect. The reply has the number of texels over ground
(`mapped`), under nearby pieces (`covered`) and the settings for `mesh_tint`. Save any placement
corrections in the scene before using the result.

For a mesh with [bank layers](../../crates/land/Bank.md), copy the approved preview into
`assets/maps` and add the line below to each panel. Leave the existing ground layers in place.
If starting with the plain box above, replace its single material with bank layers first.
Only still opaque meshes using `terrain_look.bank` can display a mesh tint. A terrain grid uses
its own paint map.

```text
terrain_look.mesh_tint = { texture = "maps/tint-bank.png", center = [0,14], size = [6,4] }
```

- `center` and `size` are world X,Z and full extents in metres. Leave a margin of `reach`
  on every side. White at the border and over holes preserves the ground.
- `pixels` defaults to 1024 on the longest side. Choose 16 to 4096 per axis, up to
  8,388,608 texels. Give each small stone several texels and keep texels close to square.
- `reach` in metres (default 0.12) limits how far a piece blocks the sky. Start small.
  Compare from the side under both low and high sun. If a large dark halo follows a rock,
  shorten the reach or lower the stain. A contact map does not repair a placement gap.
- Restrict `pieces` to solid props resting directly on the surface. The bake treats the
  space between the lowest and highest selected piece in each column as solid. Keep roofs,
  raised decks, overhangs and moving objects out of the selection. Rebuild after moving
  pieces or reshaping the ground. Direct sun and its shadows stay dynamic.
