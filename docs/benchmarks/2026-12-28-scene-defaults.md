# The cost of a naturalistic sky

28 December 2026 · Apple M5 Pro · 64 GB · macOS 27.2.1 · Metal · 1920 × 1080

How much GPU time does `style = "naturalistic"` add to a moving view of the
[brook and stone shelter](../../kits/material/natural/demo/brook.toml)? The scene has 151 lines
and uses the existing material kit and boulder model. It needs no art script. The engine finds
275 probe positions in two grids, lights both lanterns and joins two water levels with a 2.25 m fall.

The median was **16.54 ms without the style** and **16.12 ms with it** (−0.41 ms).
The middle half of each run spanned 12.52–17.41 and 15.96–16.63 ms respectively.
The spread without the style is too large to infer a speedup.

## Turn off one feature at a time

Each row starts from the styled scene. The last column subtracts the edited median from the
styled median before rounding. A positive number means the feature took more time in these runs.

| Feature | Edit inside `sky` | Edited GPU ms | Middle half, ms | Added ms |
|---|---|---:|---:|---:|
| Bounce light | `bounce = false` | 16.58 | 15.34–17.92 | −0.46 |
| Lamp light and shadows | `auto_lamps = false, lamp_shadows = 0` | 15.18 | 14.93–15.61 | +0.94 |
| Weathering | `weathering = false` | 16.22 | 15.78–17.21 | −0.10 |
| Water contact and fall | `water_contact = false` | 14.45 | 14.18–14.69 | +1.68 |
| Tree and bush detail | `foliage = false` | 14.94 | 14.51–15.79 | +1.18 |
| Distant scenery | `backdrop = false` | 16.26 | 15.86–16.77 | −0.14 |
| Automatic focus | `autofocus = false` | 15.68 | 15.34–15.99 | +0.45 |
| Automatic exposure | `auto_exposure = false` | 16.61 | 16.12–18.37 | −0.48 |
| Motion blur | `motion_blur = 0` | 16.51 | 16.15–16.92 | −0.39 |
| Grade and bloom | Remove the grade¹ | 16.42 | 16.19–16.79 | −0.29 |
| Ambient occlusion | `reset = ["occlusion"]` | 16.57 | 16.41–16.81 | −0.45 |

¹ Use `reset = ["tone","saturation","contrast","vignette","bloom"], auto_exposure = true`
to keep the meter when removing the grade. Turning off occlusion restores the contact pass.

The biggest increases were water contact and detailed foliage. Whole-frame differences can
hide real costs. In the styled run the median time in passes named `motion blur` was 0.677 ms,
even though the run without blur took longer overall. The exposure meter took 0.034 ms,
autofocus 0.013 ms, the focus pass 0.491 ms and lamp shadows 0.393 ms.

One run per setting on a shared Mac. Small differences can be noise and the rows do not add up.
The features share passes, change the geometry drawn and affect one another. The GPU span excludes
loading, baking and control commands. The critic runs only on request.

## Repeat

From `kits`, copy `material/natural/demo/brook.toml` to `material/natural/demo/measure.toml`.
Insert the following immediately below `camera.fov = 46`. Leave the remaining entities in place.

```toml
rig = { kind = "orbit", target = "aim", distance = 8.2, height = 1.2, yaw = -87, pitch = -4, spin = 90, solid = false }
[entities.aim]
at = [0.4, 0, -0.6]
```

Run the commands in one `agentengine turn --long` script. Use the default development profile
without a window. Run once for each sky in a fresh process. For the plain
version remove only `style = "naturalistic"`. Use a separate output file for each run.

```sh
agentengine run --scene material/natural-measure --seed 1 --timeout 600 "step 36; shot --size 1920x1080"
agentengine call pace count=42 'size=[1920,1080]' detail=true --json --all > frames.json
agentengine do quit
```

Discard the first ten frames. Take the median of the 32 `whole` GPU spans at ticks 47–78.
The initial shot warms the scene. No screenshots or meter readbacks enter those spans.
