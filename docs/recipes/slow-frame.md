# How do I find out why my game is slow?

<!-- words: slow, runs slowly, slow game, fps, frame rate, framerate, performance, profiler, Profiler, lag, stutter, optimise, optimize, optimization, draw calls, batching, frame time, stat unit, monitor, ms, speed, GPU, CPU, too many objects, upscaling, upscale, render scale, resolution scale, dynamic resolution, screen percentage, FSR, DLSS, MetalFX, 4K, lod, lods, level of detail, heavy model, triangles, polygons, poly count -->

First ask whether it is the step or the picture. `stats 30` draws this moment thirty times and prints how long each pass
of the picture took and how many triangles and draw calls it has; `last .. ticks` is the time of your `step`.

```sh
agentengine run "step 300" --release
agentengine stats 30
agentengine motion "hold w; step 120"
agentengine critic --release
```

Measure with `--release`, because a build for work is several times slower in the step. `motion` names the pictures that
came too late and who was to blame, `critic` says why ticks and pictures take long.

If a desktop window has twice as many pixels in each direction as you expect, measure at that
larger size. Try a ceiling on the main 3D view before giving up smooth edges. Compare the same
walk with and without the ceiling. Below the limit the view stays at its original resolution.

```sh
agentengine run "set world/sky/sky/render_height 900; shot --size 2560x1440; call drawn" --release
```

`call drawn` reports the actual `scene_size`. Here it should be 1600 by 900 on a game with a sky
named `sky` and no player override. The pass `enlarge` follows the edges of the scene. Sprites, text
and menus are drawn after it at full resolution. Count its cost too. It reads one picture and no earlier
ones, so check small moving leaves, highlights and the thinnest railings. A part or `shot --fine 16`
uses the requested resolution directly. Use a normal full shot to see the player's picture. Leave out
`sky.upscale`: [several pictures](temporal-upscaling.md) cost more than the full size in the scenes measured.

Set `sky.render_height` to zero for native. In Rust a game can supply
`Preferences { render_height: Some(900), ..Default::default() }` or let the player choose with
`ui.render_height("3D resolution")`. The player takes precedence, then
the game, then the sky. To start at native and offer a choice later, set
`render_height: Some(0)` in `Game::preferences` so the filter is ready on the first picture.
The Game choice clears the override and Native asks for zero. A purely
2D game, a portrait shown in the scene and a mirror keep their own resolutions.

- **The step** is slow: a loop over all with a loop over all inside. Ask the physics instead, with `overlap` or `ray`.
  Many bodies that never rest cost too: `can_sleep` is on unless you took it off, and scenery needs no `body`.
- **`shadow`** is high: `shadow = false` for the material of small and far things, and for lamps, which need six times
  the work of a spotlight.
- **Many draw calls**: a hundred things alike should be one `scatter`, or share a prefab, a model and a material.
- **`solid`** is high: too many triangles in models, or `lens` and `reflection` switched on. `agentengine describe sky` tells
  what each effect costs, and the settings page lets a player choose the `Preference::Quality`.
- **A heavy model**, of 10,000 triangles or more, gets coarser versions for the distance by itself. `agentengine check
  --model FILE` tells how many triangles they have, `describe assets` how a rule changes that. With `solid = {}` all its
  triangles can be hit, which costs at the start: a simple `collider` in its place does not.
- **A stutter now and then**: something is loaded in that tick. Prefabs that the scene names are ready, so name in a scene
  what is spawned later. In a window, [`--frame-log`](../Faster.md#how-often-does-a-game-send-a-picture-to-a-window)
  writes for each picture whether a refresh was missed and which part of its work took how long.

A game that stands still in the window takes no time from the computer; numbers of a window on a screen of 60 pictures a
second never go below its rhythm, so ask `stats`.
