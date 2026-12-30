# How can I draw a smaller 3D scene from several pictures?

<!-- world: space -->
<!-- words: temporal upscaling, FSR 2, MetalFX, render scale, render_height, reconstruction, supersampling, jitter, anti-aliasing, --settled -->

Both ways, `fsr` and `metalfx`, cost **more than drawing at full size** in the two scenes measured,
so they do not make a game faster. For that see [a slow frame](slow-frame.md). Milliseconds of the card
for the whole picture on an Apple M5 Pro, in a hall and in a yard:

| Window | Full size, four samples | `off`, two thirds | `fsr`, two thirds | `metalfx`, two thirds |
| --- | --- | --- | --- | --- |
| 1920 by 1080 | 0.76, 0.71 | 0.72, 0.53 | 1.82, 1.78 | 1.84, 1.81 |
| 2560 by 1440 | 1.04, 1.05 | 0.78, 0.73 | 2.94, 2.92 | 2.96, 3.43 |

A scene that takes far longer for each pixel could gain. Measure yours before you choose.

`off` is the default. It enlarges one picture with four samples per pixel. The others can show more of
thin posts and fine patterns while the view stands still, and have these faults:

- What moves behind glass smears.
- Bright lamps can have a coloured rim.
- In leaves, and when a lot moves, they are less exact than `off`, and a thin edge can shimmer.
- `metalfx` makes thin lines before a bright sky too dark, and tints them in motion.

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
