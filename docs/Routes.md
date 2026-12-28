# Compare the same walk twice

Use `agentengine critic --route` to repeat a few inputs, check a goal and compare pictures of the same moment.
It runs a separate headless game with its own player. Your running game stays where it was.

Save this as `routes/path.toml` in a new 3D game. Replace the names and inputs with your own as you build the scene.

```toml
seed = 7
size = [1280, 720]
setting = "day"
variant = "base"

[[view]]
name = "start"
play = "step 3"
subjects = ["ground", "player"]
expect = ["menu == false", "taken == 0"]
visible = ["player"]

[[view]]
name = "walk"
play = "hold w; step 10"
frames = 3
every = 2
subjects = ["player"]

[[view]]
name = "sideways"
play = "release w; step 1"
eye = [0, 1.6, 4]
target = [-2, 1, 0]
frames = 5
pan = [0.04, 0, 0]
crop = [200, 160, 720, 400]
fine = 8
support = ["wall"]
visible = ["wall"]
```

```sh
agentengine critic --route path --out .x/before --check
# Change a material or shader. Change the variant label to describe it.
agentengine critic --route path --out .x/after --against .x/before --check
```

A name means `routes/NAME.toml` in the game. A path ending in `.toml` is relative to the caller.
`--out` must name a new directory. Without it each run gets a fresh place in `.x/critic`.
With MCP use the `check` tool with `route`, `out`, `against` and `strict`. Use `--json` for the CLI report.

## Play and look

- A route starts with `seed` (default 1), optional `scene` and `size` (default 1280 by 720, up to 4096 per side).
  `setting` and `variant` are labels. Set the actual light and effects in the game. Keep a separate baseline for
  each setting and size.
- Each `[[view]]` has a unique name. Play proceeds in order, carrying the state and held keys forward.
  `play` takes a script or a `.play` file inside the game, relative to its root. The first script can supply
  `start --seed 7 --scene main`. If the route names a seed or scene too, the two must agree.
  Use inputs, `send`, `set`, conditions, `repeat`, `until` and `step`. Pictures, state requests and `quit` in
  scripts are skipped. Saves, other output files and uncontrolled real time are refused.
- Without a pose the view uses the game camera and HUD. Give `eye` and `target` in world metres for a free camera
  without the HUD. Its optional `fov` is vertical degrees, default 50.
- By default one picture follows `play`. With `frames` from 2 to 240 give **one** of `every` or `pan`.
  `every = 2` advances two ticks between pictures. `pan` translates both eye and target by the given total vector,
  evenly over the frames, with time frozen. It isolates sampling from animated surfaces and gameplay motion.
  For a normal-speed clip of the actual traversal, run the same inputs with `agentengine film --clip`.
- `subjects` lists entities to inspect. A row includes available scene, mesh and material sources, selected shaders,
  component names and the fraction of a coarse visibility grid occupied by the subject. A node can have several
  shaders. An unknown shader or missing grid is left without a value. Check the relevant surface before assigning
  a fault to an effect.
- For diagnostic pictures add a top-level `passes = ["depth", "normal", "roughness", "owners"]` before the first
  view. Other passes are `albedo`, `metallic`, `lighting`, `occlusion`, `overdraw` and `wireframe`.
  The pass sheet includes findings and caveats in the manifest. The separate `owners` image assigns colors to
  solid entities by matching geometry to depth. Read its per-frame legend. Black is sky or unmatched depth.
  It cannot identify a transparent surface or distinguish two materials on one mesh.

## Decide what must hold

`--check` fails for any failed or unknown check, or if there are no checks. A [map](#check-streaming-on-a-map)
adds checks automatically. Plain capture keeps going after a failed view check so the failure and recovery
both have evidence. A script error stops play.
Top-level `expect` and `until` steps in a completed script also count. Conditions inside branches are left out.
The visual review always remains open.

To check a blocked goal, play the same inputs with the obstacle present and removed. Use `visible` for the
line of sight and a view's `expect` for the outcome, such as a pickup counter after 55 ticks of walking.
Keep that expectation out of `play` when you also want a picture of the failure and a retry in the same run.

| Field in a view | What it checks in each frame |
| --- | --- |
| `expect = ["won", "score >= 1"]` | Each condition uses the same state paths and comparisons as `agentengine expect`. |
| `visible = ["goal"]` | At least one grid cell of the named mesh is visible. This is approximate. Tiny or cutout objects and the HUD need a look by eye. |
| `support = ["post"]` | A low vertex of this root prop lies within 4 cm of another surface. Up to five rays look down 3 m, skipping the prop and water. An unresolved ray without a known contact leaves the result unknown. |
| `min_contrast = 30` | The 95th minus the 5th percentile of display luma is at least 30 on a 0 to 255 scale. |
| `max_crawl = 6` | From the second frame of a frozen pan with `fine` at least 2, the mean change in signed error stays at or below 6. |

Use a **crop** around a known reflection with a bright and a dark feature before requiring contrast.
For water with `water_optics`, take a separate view with `play = "set world/pool/water_optics/view hit"`.
Choose the actual name of your water entity. `confidence`, `reflection`, `fallback`, `refraction` and
`transmission` isolate other contributions. Restore `surface` for play. These colors still pass through the lens.
A contrast change alone cannot prove its cause. Leave intentional darkness unconstrained.

`crop = [left, top, width, height]` selects full-resolution pixels from the top left of the image.
`mask = [[10, 20, 60, 40], [150, 90, 15, 12]]` omits rectangles in those same full-image coordinates from
image measurements, for example a moving fringe of foam. The stored pictures remain intact.
Use a region that stays in view and mask newly revealed surfaces. Screen positions are compared directly.
Check that an excluded effect actually moves. For example, record foam at several ticks and capture each
tick again with only foam disabled. Compare the water and an unmasked patch of dry land separately.
The masked measurement alone says nothing about the quality or motion of the foam.

`fine = 8` adds an eight-sample reference at each pose, from 2 to 64 samples. It increases capture time.
The metrics use RGB channel values from 0 to 255. `error` is the mean absolute difference from the reference.
`crawl` averages the absolute change in **signed** channel error between successive pan frames, from 0 to 510.
`gradient` averages absolute differences to the right and below within the measured pixels.
`gradient_ratio` divides that by the reference gradient when nonzero. A smaller crawl value alongside a drop
in detail can mean blur. Check the full crops before deciding. Calibrate `max_crawl` separately for
each size and pan speed. A blade that is narrower than a pixel in one view can span several in another.

## Read the evidence

`sheet.png` previews up to six frames, paired with matched earlier ones when supplied.
The first failed or unknown check in each view gets priority.
`manifest.jsonl` holds one row per full-size PNG with the inputs, scene, seed, tick, requested view, actual camera
and lens, lighting, settings, state hash, retained log counts, subjects, checks, build, available Git revisions,
draw counts and timings. The `replay` arguments repeat the capture from the original working directory in a new
output folder. Keep the route and any scripts beside the game. A missing Git revision is `null`.
To identify uncommitted edits, the CLI also records FNV-1a
fingerprints of the executable, game and engine. It reads the source, asset and shader trees, Cargo manifests,
lockfiles, build scripts, `input.toml` and `kits.toml` at the project root and in engine crates. It skips links,
`.git`, `.x` and `target`. Keep the source and assets for both runs. An interrupted sequence leaves
`partial.jsonl` in place of a complete manifest.

The `drawn` entry and `call drawn` include the triangles the GPU chose for assemblies, such as a
scatter of stones. `assemblies` breaks out their part of the main view, all shadow maps and the two
sun maps. `mirror.assembly_triangles` is their part of the reflection. `draws` counts commands, where
one can draw many copies. Check `triangle_counts` before comparing reports. A `direct` count (or
one from an earlier version) leaves out indirect triangles. Reading back these counts can wait for
the GPU, so it happens outside frame timing. To trace a hitch, check the running totals before
and after it. `view_allocations` counts new sets of render targets, `rebuilds` counts draw list
rebuilds and `pipelines` counts pipelines made on the device.
With probes, `probe_stats.bakes` counts geometry bakes and `probe_stats.lit` counts directions
and lamp positions that required new indirect light. Watch both while the sun moves. A new
direction can pause a walk even if the three stationary skies are already in the cache.
Use `sky.probe_suns` for a bounded set of prepared directions on a time-of-day route.

`--against` takes an earlier complete directory. The route and view names, order, input history, seed, tick,
scene, setting, camera, size, sampling and measured region must match. Exposure and tone must also be known
and locked for a pixel comparison. `difference` is the mean absolute RGB difference. An unequal state hash
is reported separately and fails `--check` even when the same view can be compared. Review any deliberate
state change before accepting a new baseline. Retuned views deserve their own comparison.

Adding plants or editing fog can change the full state hash. When you intend to compare artwork across
such an edit, use `--compare-art` with a route and its earlier capture. Keep `--check` to enforce the
other requirements.

```sh
agentengine critic --route path --against .x/before --compare-art --out .x/new-art --check
```

This skips only the automatic failure for unequal state hashes. The views, exposure, masks, inputs and
ticks must still match. Keep the same expectations in the same order, including visibility, support and
image thresholds. A failed or unknown requested check still fails `--check`. With MCP use `compare_art`
alongside `route`, `against` and `strict`.

The summary and `report.json` count frames with unequal hashes as `state_changes`. Each frame retains
`state`, `baseline.state` and `baseline.state_changed`. The `baseline.matched` field concerns the image
comparison only. Gameplay equivalence remains unknown. Test the player's actions and outcomes separately
before replacing the baseline.

`report.json` summarizes samples of the ordinary pictures. CPU milliseconds cover composition and recording.
GPU timestamps include the whole frame and individual passes when available. The report sums repeated passes
with the same name within a frame and counts only the frames in which they ran. The timings exclude PNG encoding
and separate diagnostic or reference draws. The first image may include loading work. Variance is the population
variance in squared milliseconds. Real-time pacing and total process memory remain unknown. For speed decisions, use
`--release`, repeat paired runs with the same warm-up and follow [Faster.md](Faster.md).
A reflection pass accounts for only part of the cost of drawing water.

## Check streaming on a map

On a [map](../crates/game/Maps.md), keep the camera still while an anchor crosses a boundary.
For example, add a view like this to the walk. Adjust the inputs and the pose so the changing square
fills the picture. Start a few ticks before the cell arrives or leaves.

```toml
[[view]]
name = "crossing"
play = "hold w; step 40"
eye = [8, 3, 12]
target = [8, 1, 0]
frames = 20
every = 1
```

For a return test, capture a settled view at home, travel far enough to unload a cell, take another
picture, then come back. Repeat the same camera and image size. Fixed `eye`, `target` and `fov` make
the views repeatable. Allow time for the last batch at each end. Check `map.live` and `map.pending`
in the manifest. The summary tells how many picture pairs and settled returns were measured.

- `map.waits` names each late cell and the time the step blocked (`wait_ms`). `lead_ticks` counts ticks
  from the latest request or restart to collection. `prepare_ms` measures work on land, scatter,
  colliders and navigation, excluding queue time and reading entities. Preparation can overlap a
  wait. Only waits count towards the 16.67 ms limit for one tick. Increase `ahead`, use a coarser
  terrain grid or reduce objects per cell. Headless play can consume the lead faster than real time.
- `metrics.jump` measures the mean absolute RGB change in the unmasked crop when the live cells or
  selected levels change. A value above 12 fails. It needs consecutive ticks, the same camera, light,
  settings and region, and locked exposure. Inspect both images named by the check. Mask unrelated
  motion before attributing a jump to a cell. A moving camera or skipped tick leaves the value absent.
- `map.coverage.holes` lists grid squares with fewer than 16 samples across the live, distant and group
  levels. The count is before camera culling. Empty squares and cells without distant geometry are
  skipped. It cannot detect cracks in a mesh.
- `map.stale` records warnings that the previous distant scenery was shown during a cook. The critic
  also refuses to judge an unfinished cook. Run `agentengine cook --far` and repeat the capture.
- `map.active_bytes` subtracts unused cached bytes from resident stream bytes. An increase on a settled
  return to the same live cells from the same view fails. Different views can need different numbers
  of grass patches. Compare `drawn.stream.cells` at the two ticks. A change in the game can also add
  resources. The check alone cannot establish a leak.

`report.json` collects these measurements under `capture.map`. Exact pictures wait for uploads, so a
route can miss a problem visible only while a window waits for an upload.

## Try a known failure

In a new 3D game, save this small scene as `assets/scenes/pool.toml`. Its blue marker and green post stand
in still water. The scene needs no imported models.

```toml
[entities.sky]
sky = { mood = "day", sun_energy = 0, shadows = false, fog = 0, glow = 0, contrast = 1, vignette = 0, occlusion = 0 }

[entities.eye]
camera = { fov = 55 }
at = [0, 1.25, 3]

[entities.floor]
mesh.box.size = [7, 0.1, 5]
at = [0, -0.8, 0]
material = { color = "#cccccc", finish = "unshaded", texture = "checker", tile = 0.5 }

[entities.marker]
at = [0.8, 0.78, -1.65]
mesh.box.size = [0.9, 1.35, 0.12]
material = { color = "#0000ff", finish = "unshaded" }

[entities.post]
at = [0, 0.025, -0.5]
mesh.box.size = [0.12, 1.55, 0.12]
material = { color = "#00ff00", finish = "unshaded" }

[entities.pool]
at = [0, 0, 0]
water = { size = [20, 20], mirror = true, waves = 0, foam = 0, clear = 0.75 }
water_optics = {}
```

Save this as `routes/mirror.toml` and run `agentengine critic --route mirror --check`.
The first crop should have both bright and dark pixels in the hit view. Turning off the mirror removes the
bright pixels. Expect a failure for `disabled`. For a recovery test, duplicate that view at the end, name it
`restored` and change `false` to `true`. The bright pixels should return even though the earlier failure
still gives the command a nonzero exit status.

```toml
seed = 9
scene = "pool"
size = [240, 160]

[[view]]
name = "hit"
play = "set world/pool/water_optics/view hit"
eye = [0, 1.25, 3]
target = [0, 0.88603, 2]
fov = 55
subjects = ["pool", "marker"]
crop = [130, 76, 62, 54]
min_contrast = 100

[[view]]
name = "disabled"
play = "set world/pool/water/mirror false"
eye = [0, 1.25, 3]
target = [0, 0.88603, 2]
fov = 55
subjects = ["pool", "marker"]
crop = [130, 76, 62, 54]
min_contrast = 100
```
