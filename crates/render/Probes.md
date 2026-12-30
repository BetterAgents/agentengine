# Light that goes from wall to wall

```rust,ignore
let grid = ProbeGrid { center: Vec3::new(0., 1.5, 0.), size: Vec3::new(8.4, 3.4, 4.4), spacing: 1. };
view.environment.probes = Some(Arc::new(Probes { grids: vec![grid], ..Default::default() }));
```

A probe is a point that knows how much light comes to it from each side. A surface within the grid mixes the eight
around it, and takes that in place of `ambient`. In a game that is the component `probes`, see `agentengine describe
probes`. `None` is the default and costs nothing: no pipeline, no pass, no byte of the pictures.

One grid and several are two kinds of view. `Renderer::load` and `preload_with` make all pipelines for the kinds that they
are given, also those of a bake. A game does not load in advance: without a cache of the system the first picture of a
window with probes waits for its pipelines, 0.8 s on an M5 Pro, as the first one with `air` does. A small grid in the scene
of the title takes that to the start.

## From the ground up

Set `sky.bounce = true` on the first sky. Run `agentengine call probes` with no arguments to see the
grids, sky share, probe count, storage and [lamp settings](Lamps.md) for the current view. This also works
with `--no-gpu`. The command returns scene text in `toml`. Copy it into the scene to take control of the
boxes. Any explicit `probes` take precedence over placement, even when bounce is on.

The wide grid covers terrain and floors. Short rays look for upward faces on still meshes at least
75 cm across, then for headroom underneath. The spacing starts at 2 m and increases to fit 320 points.
The same visibility tests as a suggested walk fit up to three finer grids under roofs at least 1 m
across. They end at the eaves, within 512 points in all. A surface outside keeps its own sky.
If there is no suitable floor there is no automatic grid.
Use a hand box for a narrow bridge, a cave deep in one model or a small space on a very large map.

In the wide grid `sky.probe_sky` keeps a share of ordinary sky light and reflection, 0.38 by default.
The rest comes from what each probe sees through leaves and between trunks and what the ground throws
back. With local grids and a nonzero sky share, this box blends light smoothly through foliage and
fades to sky over one more cell. The closer grids still reject light through walls, so a closed room stays dark. To keep this mix when copying
the boxes, also set `sky.probe_sky = 0.38` and `sky.local_probes = true`. The share applies to the first
grid in scene order. Set it to 0 for full bounce or 1 for open sky. In the renderer the same switch is
`view.environment.probe_sky`. It defaults to 0 and changing it reuses the bake.

With `sky.bounce = true`, even hand boxes include still scattered meshes in the bake. Their transforms,
shapes, surface colours and holes count. Wind and distance fades stay at rest. The placement cache
changes with still geometry and the stored bake also accounts for materials and shaders. Camera motion,
wind, the choice of lamp shadows and entities marked `movable` leave both alone. Light colours, energy
and the sun follow the sky.

## A sun that moves

With automatic placement, the first bake prepares five directions for bounced sunlight, one at 30°
elevation in each cardinal direction and one at the zenith. The sun can then move without a new indirect light
calculation. The list in `call probes` uses degrees. To keep the same light after copying the boxes,
copy that list into `sky.probe_suns`. A list on the sky takes precedence.

For a closer match along a particular path, set `sky.probe_suns = [[17, 75], [45, 107], [60, 148]]` before the first
picture. Keep the same list for the whole walk. Each pair has the elevation and heading in degrees
of `sky.sun`. Include every place where the sun comes to rest. In the renderer give
`view.environment.probe_suns` the corresponding vectors from the scene towards the sun.

The first picture now prepares the bounced light of all these directions together, even if the
sun is down. An exact direction uses its own light. In between, the weight of a direction falls
with the square of the distance on the unit sphere. The weights add up to one. The sun and fill
still cast their shadows from their actual directions. Only what comes back from the walls is
approximate. Under a deep roof try extra directions near the point where the sun clears its edge.
With just one, the bounce keeps that direction all day but follows the color and energy.

Each direction costs one more source in the bake and the file. Up to 16 fit in the list.
With manual grids an empty list gives a new source for each new direction that shines.
Time a transition from a warm file too. If the file holds only the end points, preparing a new
direction on the way between them can take longer than on a cold start with its geometry still
in memory. Inspect `call drawn` before and after. Neither the geometry bake count nor the number
of indirect light calculations should grow for a sun moving under a fixed list.

## Keep the sky beyond a shelter

With probes, the default light beyond all grids is the baker's estimate of the open sky. For a small roof in
a larger outdoor scene, set `sky.local_probes = true` on the sky entity, or `view.environment.local_probes = true`
in the renderer. Exposed surfaces keep the same ambient light and sky reflections they have without grids.
The change fades in over the usual half cell beyond a grid. A wall inside the grid still stops light.

The switch uses an existing uniform buffer. Changing it needs no new bake, pipeline, texture or pass. At the edge
and outside, a rough surface can sample the sky again. Fitting a smaller grid still saves bake work. Check the
transition on a rough metal surface as well as on the ground.

## Find places for grids before a bake

In a running game, even with `--no-gpu`, give a few places along the walk in world metres at body or eye height.

```sh
agentengine call probes 'samples=[[0,1,0],[3,1.5,2]]' budget=128
```

The same preview in a test is `play.suggest_probes(&places, 128)?`. Give 1 to 256 positions, also on different floors.
The tool looks for a roof within 5 m, leaves within 8 m or walls on three sides within 4 m. Near an eave
it also checks half a metre to either side along a clear path. It groups steps that see one another and saves room for later shelters. It tries
wider spacings to fit the budget or avoid solids while keeping probes visible, then smaller boxes if needed.
`budget` counts existing probes too and defaults to 512 in the command. The renderer checks each grid and the total.

- `coverage` has one entry per sample in order. `shelter_at` gives the nearby point under an eave when the sample
  itself has open sky above. `visible` counts neighbours in the finest grid with a clear line to the original sample.
  Check sheltered samples with zero visible probes, positions inside solids and warnings about thin walls.
  Open ground usually needs no grid.
- `probes` counts the points and `bake_faces` the initial views, six per point. The baker may draw some again.
  `gpu_bytes` is the probe data for one view including texture padding between grids. It excludes device alignment,
  the scene and the workspace for baking or relighting. `estimated_bake_ms` is unknown unless you give
  `ms_per_probe`, the time of a fresh bake of similar geometry and lights in milliseconds divided by its probe count.
- The preview edits nothing. Copy the `toml` for the new entities into a scene, then check `shot --overlay probes`
  and `stats`. Remove these entities to go back. The game keeps the bake for the next start and for export.

This is a geometric estimate before the baker moves any points. It uses the triangles of static meshes and a coarser
surface for terrain. Movers and their children, glass and solid meshes marked for sway are skipped.
Cutouts sample texture alpha at the mesh UV, even when they sway. Model materials also apply the texture
transform and the alphas of the material and vertices. The preview counts up to 4000 nearby shapes per
scatter within 150 m of the centre of the walk. Leaves can give cover without being counted as walls.
Rays do not evaluate shaders and can miss thin or unclosed walls. Check both sides.

To test a ray the preview looks up nearby instances, then small groups of triangles in the original mesh.
Copies share a search tree, built when a ray first reaches one. The preview reserves up to 48 MiB for tree nodes,
temporary leaves and records for meshes and instances. This excludes the scene, mesh data and lookup tables.
If a route needs a larger index the tool names the piece where it ran out. Try a shorter walk or split that mesh.

If a corner goes too dark, keep the camera, lamps and exposure fixed. Try the same picture with `sky.occlusion`
at zero, with white in the red channel of `orm`, then with any shadow painted into vertex colors removed. Change
one at a time. A probe already knows about the walls. Screen and material occlusion both reduce ambient light,
while dark vertex colors also reduce how much light the surface throws back. Keep the detail that each adds.

## A moving wall or door

Leave the opening clear in the still mesh. In a game put `blocks_light = {}` on the panel and give it a box
with `solid = {}` or a box collider. A compound collider can have up to eight box parts, each with its own
offset and rotation. Or give the panel `blocks_light = { size = [0.2, 2, 1], color = "#bd4934" }`.
These are whole lengths in local metres. The default color is that of the material. The entity and its
children stay out of the still bake. See [Light through doors](../../docs/recipes/light-through-doors.md).

In a renderer keep the moving meshes off `Probes::layers`. Give `view.environment.blockers` an `Arc<Vec<Blocker>>`
inside `Some`. Each box has a stable key, a world pose with unit axes, half lengths in metres and linear color.
Pass an empty list to `load` or `preload_with` if the first picture has the boxes hidden. This prepares the
three compute pipelines. A view with no boxes uses the ordinary baked light.

When a streamed cell waits for a replacement, the box stays with the panel that is still drawn. In a game
the panel can sit on the marked entity or one of its children. In a renderer set `blocker_panels` to
`Some(Arc::new(HashMap::from([(key, node)])))`, where `key` identifies the box and `node` draws the panel.
A box without a panel moves at once. A change to a lamp lights the visible boxes in that same picture.

Up to 64 boxes fit. Each must reach a grid. Each grid uses the 32 boxes nearest its center, measured to the
closest point on the box, with ties broken by key. On a change of boxes, lamp, sky or color the card works
out the light in that picture. A probe covered by a moving box takes no part until the box clears it.

The total number of probes across all grids in this view sets the work per point. Even a distant grid
can change the ray count of a small one. In a game, `Hidden` on a box or its parent stops that box from
blocking light. A `Probes` component still defines a grid when hidden. Remove the component or its entity
to take the grid out of the total. In a renderer, remove it from `Probes::grids`.

| Points | Visibility and first light | Each of the three later bounces |
| --- | --- | --- |
| 1 to 256 | 1536 rays | 1536 rays |
| 257 to 1000 | 1536 rays | 768 rays |
| 1001 to 8192 | 384 rays | 384 rays |

Each face starts with 16 by 16 directions. The 768-ray pattern takes a fixed checkerboard on every face.
At 384 rays each axis uses positions 0, 2, 4, 6, 9, 11, 13 and 15. The other three depths in a square
keep the still scene unless a nearer box shortens them. The pattern never changes with the camera or time.

The still scene is drawn once, also when restoring the surfaces from a file. A nearer moving box replaces
the hit on a ray, including its color, normal and distance. It emits no light. The box also stops light on
the way to a lamp or the sun. Cells crossed by the box ask the neighbours using the new depths. At full
resolution a part can use just one side of the cell when it supplies at least 95% of the visible weight.
Cells the box left get their original masks back. The card adds all the sources in their current colors
and throws that light three more times. The file keeps only the still scene.

Use `shot --overlay blockers` to check the fit. `call drawn` gives the box count and number of updates.
`rays_per_probe` counts the direct rays and `bounce_rays_per_probe` counts each later bounce.
`rays` gives the total direct ray budget for this picture, zero when the light stayed the same.
When the latest finished picture has timings for these passes, `blockers.latest_gpu_ms`
adds up `measure blockers`, `sort blockers`, `light blockers` and `bounce blockers` across its views.
`Renderer::probe_stats` gives the counts without waiting. `Renderer::probes` reads the individual live
values after submission. Only an overlay that needs those values before submission should turn on
`Renderer::inspect_probes`.

## Rays for everything that moves

A box fits a door. For any other shape, and for a hole in a wall that nobody marked, let the probes look with rays.

```rust,ignore
let gpu = Gpu::with_rays()?;                                   // an ordinary device never has them
view.environment.rays = Some(Rays { probes: true, ..Default::default() });
renderer.load(&gpu, &scene, &view)?;                           // before finish_loading
```

In a game that is `sky.rays = { probes = true }`, set before the game opens. Every mesh and lamp on `Probes::layers`
then counts where it is now. `Scene::set_probe_mover` keeps one out of the stored bake, which stays the light of cards
without rays. A marked wall keeps its box, and should not be on these layers as well.

- **It needs** ray queries, see `Gpu::can_trace`. Without them, or after a fault, the drawn bake lights the same
  picture and `ProbeReport::ray_fault` tells the cause and what to do.
- **After a fault** the drawn bake stays until a mesh, a material or a place changes, even if the cause is gone before.
- **An unchanged scene costs no rays.** After a change a picture traces all 1536 directions of each point again, and so
  does not depend on the ones before it, if all that moves is marked with `set_probe_mover`.
- **Mark what moves**, in a game with `movable`. The points start where the drawn bake put them, and that bake is made
  once, from the scene of the first picture. A thing without the mark that stood over a point then has pushed it aside for
  good, wherever the thing goes later. A game from a save starts with another bake, so its light differs: at one point of a
  small room by a fifth.
- **In a window**, that is after `renderer.wait_for_probes(false)`, it keeps what it can. Each direction is compared with
  the bounds of what changed, old and new, up to the depth it had, and only one that meets them is traced again. So a
  mesh behind a wall costs no rays, however it moves. Up to 8 boxes hold the changes, and more changes share them. The
  light is then that of a fresh start to the bit, except for rays that end on an edge or where two surfaces lie in the
  same place. There a card may take either, and which one can depend on what else is in the scene. In a small room that
  moved the light by up to 0.2%, and by 1.6% with all such rays pushed to one side.
- **The rest is done in full after each change**: the list of copies, the shadows of the lamps, and the light with its
  three bounces for all points, with the rays of the table above. A lamp that moves costs only its shadows and the light.
  So a small mesh far away that no probe sees costs nearly as much as a door: 2.3 ms on an M5 Pro and 1.6 ms on the
  processor with 500 points and 8 lamps. Leave off these layers what moves all the time and need not count.
- `Renderer::probe_stats` gives `ray_queries`, the most rays the picture could need. `Renderer::probes` reads back
  how many it traced, `ray_traced`, and for how many points, `ray_points`.

| Limit | What happens |
| --- | --- |
| 20,000 copies on `Probes::layers`, fewer if the card holds fewer | the drawn bake, with a fault that names both numbers |
| Cutout images beyond the space for their masks | the drawn bake, with a fault |
| A cutout that uses a render target | the drawn bake, with a fault |
| Any other render target on a surface | counts as white |
| Bent figures, glass, and versions of a mesh that begin further away | not seen, as in the drawn bake |

One renderer has one light for all its views. Two views share it with the same grids, layers and `rays.probes`. If they
differ, each switch between them works everything out again.

## What is worked out without moving boxes

1. **What each probe sees.** The solid scene is drawn from every probe into six pictures of 16 x 16: color, normal, own
   light and distance. That is done once, and again when something solid changes. *A bake.*
2. **Where the light of each source goes**, each alone and white: the sky, what shines by itself, each direction of a
   sun and each lamp with its shadows, then three times from wall to wall. That needs no drawing of the scene but for the
   shadows. *Lit once for each place of a lamp.*
3. **The sum**, with the colors of this picture. So a lamp that flickers, changes its color or goes out costs a sum of a
   few numbers and is right at once.

| What changes | What it costs |
|---|---|
| Color and energy of a lamp, of the sun, of `ambient`, `ambient_along` | nothing |
| A lamp goes on that was off when the scene was baked | nothing |
| A lamp or sun goes where none was yet | step 2 for this one |
| It goes where one was before | nothing. 6 MB of that are kept, for 500 probes 260 places |
| A node of `Probes::layers`: its place, mesh, material, or whether it is there | everything |
| A node of another layer | nothing. It takes the light, and neither throws any back nor stops it |

A picture is what follows from the scene, whatever was drawn before: it waits until the probes are right. With
`renderer.wait_for_probes(false)`, as games do in a window, each picture only does one step of a bake and shows the light
of before until the new one is there. The last step has all lamps at once, and a lamp in a new place holds up its picture.

A sky that is brighter on one side counts as six sources, one for each side. So one that turns into another costs nothing.

`renderer.keep_probes(store)` keeps bakes between two starts, by a name that holds everything of influence: meshes,
materials with their pictures, the text of the shaders, places, the grids and the version of this code. It begins with
`Probes::name()`, that of the grids alone, so a store can tell the old bakes of a scene from those of another. The light
of a lamp gets into the file when two pictures one after the other have it in the same place, or the first one of a bake.
So a lamp that swings is worked out in each picture, but not written.
`renderer.probes()` tells where the probes are, their light, and what the last bake took. A picture without probes has none.

## Why no light comes through a wall

Each probe keeps one over the distance to what it sees, in the same six pictures. That number changes evenly along a flat
wall, so what lies between two texels is exact there, and a probe behind a wall gets the weight 0 and not a small one. A
point asks 10 cm in front of its surface and 5 cm nearer to the eye, as a smooth edge has pixels whose middle lies within
the next wall. A point that no probe sees is dark. Probes that lie within something move out through its nearest side, up
to half a cell, or count for nothing.

Asking eight probes for each pixel would take too long. So each cell has 2 to 12 parts along each axis, 13 cm wide up to
a spacing of 1.5 m, and `sort` in `probes.wgsl` finds out for each who sees all of it, by up to 125 points and by the
walls themselves. That is nearly always one probe, two beside each other, four of a side or all eight, and the card mixes
those by itself, in three samples of a texture. Where a wall goes through a part, a plane within the wall tells on which
side the light is. If none of the eight sees a part, the nearest one outside of the cell that does stands for them. Only
where a probe sees half of a part, or two rooms meet, are they asked one by one. That is one pixel in twenty or so.

Light is kept as a square: a white surface that faces along `n` throws back `(dot(xyz, n) + w)^2`. So it is never below
zero, takes no division, and the card may mix it.

A rough surface takes its sheen from the probes too. Without them it mirrors the sky, also under a roof. A polished one
still does, up to a `roughness` of 0.3, as light from everywhere shows no shapes.

## Limits

- 8192 probes in up to 16 grids, and 250 beside each other. On an M5 Pro 500 take 0.4 s, and 2.7 MB on the disk. 6900
  take 2 s with a wide spacing, and then one picture of a window waits for most of that.
- Reading them takes 0.12 ms of a picture of 1920 x 1080, and 0.2 ms where walls fill all of it, or 0.24 ms with two grids
  there. 2560 x 1440 takes 0.2 and 0.3 ms. A slow clock of the card doubles that, as it does with all else.
- A wall holds the light back from 20 cm on. A thinner one does too where the probes are asked, and not surely elsewhere.
- Every room needs a probe that sees it, and a corner that none sees is black. Three along each side of a room are good.
- What a probe sees ends in steps of about 15 cm, as coarse as its small pictures, for example on a wall beside the end
  of a roof. A smaller `spacing` makes them smaller and weaker.
- The light of a grid goes over into that of outside within half a cell beyond it. What faces away from the grid has the
  light of outside at once. So let a grid end in the outer walls. The ground before an open door still has a little of
  the light within, up to half a cell far.
- As in the picture, nothing nearer to a lamp than a 64th of its range stops its light, or than `LampShadow::near`. With a
  range of 12 m that is 19 cm: a lamp that is nearer to a wall than that also lights the room behind.
- Through a gap that is narrower than a tenth of the way to a lamp comes less than two thirds of its light, and through a
  very narrow one nothing. With a range above 15 m that begins at a twentieth. A lamp more than 100 m away can light a
  corner of a closed house a little.
- Light is smooth: a probe tells from which side most of it comes, not that a small window throws a sharp patch. The
  shadows of the sun and the lamps are as sharp as before, they are not in the probes. Only what they throw back is.
- What blends, assemblies (`Assembly`), figures and shaders that read the scene behind them throw no light back. A shader
  without `surface_exit` stops light and is black.
- Particles and the air still take `ambient`.
