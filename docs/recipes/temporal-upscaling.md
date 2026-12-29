# How can I draw a smaller 3D scene from several pictures?

<!-- world: space -->
<!-- words: temporal upscaling, FSR 2, render scale, render_height, reconstruction, supersampling, jitter, anti-aliasing, --settled -->

Set the maximum height of the scene and choose `auto` for upscaling. At 960 by 540 this draws
the world at 640 by 360 with one sample per pixel. FSR 2 combines successive views before
the lens. The interface is drawn once at 960 by 540.

Try `off` first. It enlarges one picture with four samples per pixel, costs less, and is the default.
Upscaling can show more of thin posts and fine patterns while the view stands still. Behind glass,
in leaves and when a lot moves it is less exact, and a thin edge can shimmer. Compare both in motion.

```toml
# In place of the old one:
[entities.sky]
sky = { mood = "day", render_height = 360, upscale = "auto" }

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
let the player choose. Try a moving view on the target card before choosing a limit. FSR 2 has a
cost of its own for every pixel of the window. On a simple scene, drawing at full size costs less.

If the card, its memory or this build cannot run the method, the window goes back to `off` and one
warning says why.
