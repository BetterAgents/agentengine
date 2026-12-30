# How do I start a realistic outdoor scene and keep it looking good while I walk?

<!-- world: space -->
<!-- words: naturalistic, realism, natural, realistic, photoreal, cinematic, landscape, first person, water, daylight, vegetation, dusk, materials, scenery, starter, visual benchmark, shader, anisotropy, quality, lighting, compare, forest, grove, waterfall, woods, style, appearance, backdrop, occlusion, autofocus, motion blur, exposure, bounce, lamps -->

For a 3D level, put `sky.style = "naturalistic"` on the first sky. Try this pond in a bare
space game. Stand on the bank, approach the stone with W, then look past it to the trees.

```toml
# In `assets/scenes/pond.toml`:
[entities.day]
sky.style = "naturalistic"
[entities.player]
at = [0.12, 0, 7.5]
on_ground = { offset = 0.05 }
character = {}
player = { speed = 3, jump = 1 }
[entities.eye]
camera.fov = 60
rig = { kind = "eyes", target = "player", yaw = 0, pitch = -5 }

[entities.bank]
terrain = { kind = "flat", size = [42, 42], cell = 0.25, height = 0, rough = 0, stamps = [
  { flatten = { at = [0, 0], radius = 2.5, height = -0.8, soft = 1.5 } },
] }
terrain_look.theme = "meadow"
[entities.grove]
parent = "bank"
scatter = { plant = "tree", seed = 17, density = 9, spacing = 2.4 }

[entities.pond]
at = [0, -0.14, 0]
clearing.radius = 8
water.size = [8, 8]
water.round = true

[entities.stone]
at = [-0.8, -0.3, 2.8]
mesh.rounded_box = { size = [1.2, 1.3, 0.85], radius = 0.16 }
material.color = "#978c77"
material.weather = "moss"
solid = {}

[entities.lantern]
at = [-0.8, 0.51, 2.8]
mesh.cylinder = { radius = 0.1, height = 0.32 }
material = { emission = "#ffba64", energy = 5 }
light.color = "#ffba64"
light.range = 5
```

```sh
agentengine run --scene pond "step 20; hold w; step 20; release w; expect world/day/sky/style == naturalistic; expect world/player/transform/position/z < 7; shot; expect world/player/character/on_ground"
```

In the running game, `agentengine call appearance` shows the sky the picture uses, the view and
lines that undo the style's choices. Add `measure=true` to draw one view and read the focus in metres
and the exposure multiplier. `agentengine state world/day/sky` shows what you wrote.
`agentengine describe surfaces` lists the overrides. Keep dotted keys together. If your sky is
inline, put the fields inside the braces, as in `sky = { mood = "dusk", style = "naturalistic" }`.

- The style fills in daylight, bounce, lamp energy and up to two nearby lamp shadows.
  Inspect the grids and lights with `agentengine call probes`. Use `light.automatic = false`
  for a lamp that should keep its own settings.
- Check the damp stone at eye level with `agentengine call contacts`. A water sheet can set
  `water.contact = false`. On a named material with `material.like`, use `material.reset = ["waterline"]`
  to keep that one mesh dry. For clean stone replace the moss with `material.weather = "off"`.
- Look through the leaves at the [distant ridges](../../crates/land/Backdrop.md).
  For your own horizon use `sky.backdrop = false`. For plain trees put `natural = false` in `scatter`.
- The lens meters the current view, follows focus and exposes for 0.35 of a tick. To keep a
  fixed subject, set `camera.focus = "stone"`. Stop blur from motion with `sky.motion_blur = 0`.
  To keep an ordinary default that the style fills in, list its name in `sky.reset`.
  For example, `sky.reset = ["air", "bloom", "occlusion"]` keeps all three off.

Try `agentengine critic --scene pond "step 60"` after edits. A weak lamp note estimates the
lamp's largest share of the light on visible surfaces. A dry edge note names a mesh cutting the
water. Without ambient occlusion, contact shading can take an extra pass. The note then suggests
`sky.occlusion = 0.75`. Try the suggested line on the named entity and check the picture again.

For a larger example, open the [brook and stone shelter](../../kits/material/natural/demo/brook.toml).
From the engine's `kits` directory, run the demo with this command.

```text
agentengine run --scene material/natural-brook "step 60; shot"
```

The two stream surfaces meet at different heights. Try lowering the upper one and check
`agentengine call contacts` for the new fall and landing point. The boulder model belongs
to the demo. In a game, use your own rock with the materials from `agentengine add material/natural`.

## Start with a walk

The outdoor starts have their own hand-tuned light and quality profiles. The style flag on
`new` selects a start. The field on the sky controls one scene.
For a new first-person game try the following from a folder outside the engine.

```text
agentengine new coast --style naturalistic
cd coast
agentengine critic --route crossing --release --out .x/before --check
```

Look at the door, the view back to the hut and the waterline in the sheet. The player has to get there on foot.
The light should still lead the eye to the goal in daylight and after dusk. Listen for the change from loose gravel to
boards and a splash in the shallows. Put the eye close to something the player can reach.

1. Keep a clear walking line and a readable destination. Move the hut or trees in `assets/prefabs/headland.toml`
   and `assets/prefabs/headland/grove.toml`. Move their colliders with them. A big, detailed model can name a
   smaller collision model in `collider.shape.model.name`.
2. Try lowering the sun in `assets/prefabs/landscape/evening.toml` or giving the tide a shorter
   `water_optics.half_distance` for red light in `assets/prefabs/headland/tide.toml`.
   `assets/prefabs/quality` combines the light and tide for each profile.
3. Run the commands below from the game. Open the pictures even if every check passes. Look for floating feet,
   disappearing foliage, a reflection that pops or a cliff that ends when the player turns around.

```text
agentengine critic --route crossing --release --against .x/before --compare-art --check
agentengine run --release "step 40; hold w; step 215; release w; step 12; passes"
agentengine do "stats 40 --size 1280x720; call drawn"
agentengine do "press 3; step 95; shot"
```

Use `--compare-art` when an edit deliberately changes game state. Review the changed hashes and run
`agentengine test`. For an exact replay leave the flag out. Tick, inputs, camera and exposure must still match.
On a metered sky set `sky.auto_exposure = false` before capturing either side of a comparison.
Equal exposure corrections can give different brightness when the view changes.

Use `--quality economy` on `new` for shorter shadows, simpler edges and no water mirror. Balanced is the default
for this style. High costs more for ambient occlusion, mist and grazing texture detail. Pick a different one in
`assets/scenes/main.toml` any time. The active camera, light and player settings count when comparing measurements.
`stats` draws a repeated frame. To time a moving game use `agentengine call pace count=60 'size=[1280,720]'` while
moving. The median of a held view cannot tell you the worst cost of a turn.

For a large display, press Esc and choose the **3D resolution**. Game uses the ceiling in the quality
prefab. Economy stops at 1080p. Balanced stops at 1296p in the woods and 1440p on the coast. High and
the player's Native choice draw at the window size. Menus stay at full resolution. Inspect
`scene_size` in `call drawn` to check what you measured. Compare the [4K walks](../benchmarks/2026-12-27-environment-editing.md#display).

Add `detail=true` to get a `clock` per picture. `elapsed_ms` is the sum of `step_ms` (including file checks
and recording), `draw_ms` (until submission) and `wait_ms` (until the card and its timing results are ready).
This measures a serial headless run. It excludes presentation, input lag and the cost of sending the reply.
Keep the first frames and label them separately. The first step after an edit can set up a new recording.

On cards with timers, `gpu_unassigned_ms` is the remainder of the whole card interval after subtracting
the shares of the named passes, floored at zero. It is null without timers. A large remainder can indicate
a gap between passes. It does not identify its cause. Card work can overlap drawing on the processor.
Do not add it to the elapsed time.

For an authored wet edge, keep the stone or post's own surface and add
[`material.waterline`](../../crates/game/Surfaces.md#natural-surfaces). Copy the world's resting
water level, centre and size and the damp distance from the [bank](../../crates/land/Bank.md).
Check that the wet band crosses the seam when you walk around the model. Move the water, bank
and line together if the level changes.

When the light or the ground looks wrong, move the camera down to the height of the problem.
Use [footing](footing.md) to check that a stone actually meets the visible bank after mesh
reduction. Use [light channels](light-channels.md) to keep a lamp on the right side of a
thin wall. If a person can walk between the light and its target, try a shadow instead.
A moving silhouette needs the occluder to enter the shadow map.

For a wooded trail with a waterfall use the same profiles on a different start.

```text
agentengine new glade --start grove --quality balanced
cd glade
agentengine critic --route spring --release --check
agentengine run --release "step 90; motion --every-frame { hold w; step 540; release w; hold j; step 60; release j }; expect found; quit"
agentengine playtest --no-gpu --release --time 35s --seed 7
```

Both starts have a guide in `Game::playtest`. The bots steer and use the same actions as a player.
Keep the guide in step with any change to the path or goal. Try a detour and restart from the menu by hand too.
When moving another large level into a game, call `start.prepare_collisions(&world)` in `Game::new` after loading
the level. Building the collision models then costs time during loading. `step.physics` can reuse them after
a restart. New points, triangles, scale or a switch between a hull and a mesh call for a new shape.

At dawn a shaft of light leads to the arch. The sun climbs on approach, then the wet stone and foam
should read against the darker banks. Look back from the pool and press 3 for fireflies and the lit dial.
`sky.next` in the scene prepares that second picture in advance. `Sky::time_lapse` carries the sun
over the trees. Call `sky.use_quality_of(&profile)` on each new sky to keep the player's cost settings.
For three or more times of day, set `sky.prepare = ["skies/landscape-day.jpg", "skies/landscape-dusk.jpg"]`
on the starting sky to load both textures and measure their light before the walk. This costs memory at startup.
Time the first change in both directions. A warm second run can hide a pause.
When the scene has probes, prepare sunlight as well. Give all the skies the same
`sky.probe_suns = [[14, 85], [52, 135], [23, 245]]`, with the elevations and headings
you use. This blends indirect light between those positions. Shadows still move continuously.
Time the return to the original sun, and check that `call drawn` shows no new pipelines or
probe lighting work. See [probes](../../crates/render/Probes.md) for the cost and limitations.
Use `motion --every-frame` for unbroken frame times on a GPU with timestamps. Check the worst tick too.

For a trail alone use `agentengine add level/woodland` and the scene in `agentengine kits level/woodland`.
It includes its own terrain. For a spring alone use `agentengine add level/cascade`. Place `rill` on
its own or `rill-valley` on an existing level patch of terrain. The latter cuts the bed and clears the
planting around it. Water runs towards +Z. For this combination add both pieces and append these lines to
the woodland scene.

```text
[entities.spring]
at = [0.06, 0.008, -17.12]
prefab = "rill-valley"
```

For a custom sky, try `sky.shadow_quality = "medium"` before shortening the shadow range. It takes six samples
to find blockers per pixel and twelve on the soft edge. Low takes four and eight, high ten and twenty. Four
neighbouring pixels share results. Each setting keeps back-facing ridges from brightening a shaded neighbour.
On skies without a style, omit this field to keep the original ten-sample filter. Check a sunlit
leaf and an oblique shadow edge in motion.

`sky.shadow_error` draws solid casters with a simpler level of detail into the sun's maps, as long as it is off by no
more than this part of a texel. A small stone in a scatter can so be simpler than the boulder beside it. The default is
0.25. In a test with many detailed rocks and statues it left out 70% of the triangles, and 0.5 left out 82%. Cutouts,
moving vertices and models in pieces keep their own detail. With a coarse map the shadows of wires, railings and twigs
get a little paler. Set 0 to draw all that the camera sees of a mesh.

`sky.cull_instances = true` skips copies outside the camera and sun maps when their bounds enclose all motion.
`sky.local_probes = true` uses the local light under an overhang and keeps the sky beyond the probes.

With `sky.smoothing = "best"` try `sky.fast_cutouts = true` on a dense canopy before turning down
anisotropy. For a material with a `cut` it keeps the four alpha tests but uses one mip level
for all four. The colour, normals and roughness still use anisotropic filtering. The switch
doesn't affect the sun map, other smoothing settings or shaders that supply their own coverage.
Compare a slow pan through thin leaves against the sky, particularly on cards seen nearly
edge-on. Switch it off for a fence that loses strips or flickers. Time the same walk both ways.

## Try it in an existing game

For an engine from a Git address, run `agentengine check` first to select and cache
the revision. A preview never updates the game's Cargo.lock.
For dry ground start with the light alone. Take the same shots before and after,
and keep the exposure and camera fixed. For a trial that you can reverse, run
the following from the game folder. The first two commands leave the game unchanged.

```sh
agentengine add light/landscape --preview
agentengine add light/landscape --patch evening
git apply -p2 .x/kits/evening.patch
```

Use a new patch name each time. To undo, first restore any scene lines you changed
to use the new files. Check with `git apply -p2 --reverse --check .x/kits/evening.patch`.
If the check passes, run `git apply -p2 --reverse .x/kits/evening.patch`. If Git reports a
conflict, keep the edits and inspect the named files. The patch only covers installation.
With MCP, give `kits` the arguments `{"add":["light/landscape"],"preview":true}`, or
replace `"preview":true` with `"patch":"evening"` to prepare the patch.

For a direct installation in a new game, skip the patch above.
First `agentengine add light/landscape`. This supplies five prefabs without any geometry,
water, sound or changes to the camera. Use one in place of the existing sky. Day and dusk use the balanced
settings. The other two evening variants, `landscape/economy` and `landscape/high`, let you check the cost.

```toml
# In place of the old one, all of it:
[entities.sky]
prefab = "landscape/evening"
```

```sh
agentengine run "step 40; expect world/sky/sky/anisotropy == 4; expect world/sky/sky/shadow_quality == medium; shot"
```

Use `agentengine kits level/coast`, `agentengine kits material/natural` and `agentengine kits system/footfalls`
to see the other independent pieces. Add only those that suit the existing art direction. The command
`agentengine add material/natural` supplies textures without changing the walk. For your own route,
begin with the example in `docs/Routes.md` in the engine.
