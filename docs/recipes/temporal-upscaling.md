# How can I draw a smaller 3D scene from several pictures?

<!-- world: space -->
<!-- words: temporal upscaling, FSR 2, MetalFX, render scale, render_height, reconstruction, supersampling, jitter, anti-aliasing, --settled -->

Both ways, `fsr` and `metalfx`, cost **more than drawing at full size** in the two scenes measured,
so they do not make a game faster. For that see [a slow frame](slow-frame.md). Milliseconds of the card
for the whole picture on an Apple M5 Pro, in a hall and in a yard:

| Window | Full size, four samples | `off`, two thirds | `fsr`, two thirds | `metalfx`, two thirds |
| --- | --- | --- | --- | --- |
| 1920 by 1080 | 0.91, 0.83 | 0.74, 0.61 | 1.90, 1.80 | 2.21, 2.04 |
| 2560 by 1440 | 1.28, 1.23 | 0.92, 0.84 | 3.05, 2.94 | 3.56, 3.56 |

A scene that takes far longer for each pixel could gain. Measure yours before you choose.

`off` is the default. It enlarges one picture with four samples per pixel. The others can show more of
thin posts and fine patterns while the view stands still, and have these faults:

- Bright lamps can have a coloured rim: orange with `fsr`, yellow with `metalfx`.
- Glass that hides half or more, and particles, smear what moves behind them. Clearer glass smears little.
- In leaves, and when a lot moves, they are less exact than `off`, and a thin edge can shimmer.
- `metalfx` makes thin lines before a bright sky a little too dark, and lets them flicker more than `fsr`
  while the view stands still.

Set the maximum height of the scene and choose one. At 960 by 540 this draws the world at 640 by 360
with one sample per pixel. FSR 2 combines successive views before the lens. The interface is drawn once
at 960 by 540.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "day", render_height = 360, upscale = "fsr" }

# In place of the old one:
[entities.camera]
at = [0, 1.4, 5]
camera = { fov = 48 }

[entities.posts]
at = { line = 11, from = [-2, 1, 0], step = [0.4, 0, -0.2] }
mesh.box.size = [0.03, 2, 0.04]
material = { color = "#563920" }
```

```sh
agentengine run "expect world/sky/sky/render_height == 360; shot --size 960x540 --settled 16"
```

A settled shot starts with empty history, draws the same instant 16 times and keeps the final
picture. Choose 1 to 64 samples. For a reference take a separate `shot --size 960x540 --fine 16`.
Ordinary shots and films use no history. A window no higher than the limit draws at its native size.

Use `ui.render_height("3D resolution")` and `ui.upscale("Upscaling")` on a settings page to
let the player choose. Try a moving view on the target card before choosing a limit.

`fsr` runs on every system, `metalfx` on a Mac with macOS 14. MetalFX compiles for each size of the
window, so it works at the size at which a map was loaded. If the card, its memory or the size does not
allow the method, the window goes back to `off` and one warning says why.

`call drawn` tells the method in use under `upscale`, with the milliseconds of its passes on the card as
`gpu_ms`. With `metalfx` that number is missing, because macOS draws outside the passes that are timed.
Compare the time of the whole picture instead.
