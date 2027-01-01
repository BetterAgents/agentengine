# How do I draw outlines, toon shading, halftone or another effect over the whole picture?

<!-- world: space -->
<!-- words: post process, post processing, post-processing, post effect, full screen shader, fullscreen shader, full-screen pass, screen space shader, screen shader, outline, outlines, ink, edge detection, sobel, toon, toon shader, cel shading, cel-shaded, comic, cartoon, halftone, dots, print, posterize, dither, CRT, scanlines, vignette, chromatic aberration, pixelate, Renderer Feature, CompositorEffect, hint_screen_texture, OnRenderImage, Blit, color blind filter -->

Two looks are finished: `agentengine kits screen` shows `screen/ink`, lines around everything with light in flat bands,
and `screen/print`, a cheap print with halftone dots and plates that slip. `agentengine add` makes one yours.

For one of your own write `fn screen(at: Pixel) -> vec3f` in `shaders/comic.wgsl` and name it in `post_process` of one
entity. It gets a pixel of the finished picture, may look at its neighbours, and gives back the color. Menus and texts
lie over it.

```text
# In `shaders/comic.wgsl`:
//! numbers width=3 bands=4
fn screen(at: Pixel) -> vec3f {
    // Light in flat bands: the brightest part is rounded, and the tint stays.
    let bright = max(at.color.r, max(at.color.g, at.color.b));
    let flat = ceil(bright * at.my.bands) / at.my.bands;
    let color = at.color * flat / max(bright, 0.01);
    return mix(color, vec3f(0.06, 0.05, 0.1), outline(at, at.my.width));
}
```

```toml
[entities.look]
post_process = { shader = "comic", numbers = { width = 4 } }

[entities.pillar]
at = [3, 1, -2]
mesh.box.size = [1, 2, 1]
material.color = "#d8a13c"
```

```sh
agentengine run "step 2; expect world/look/post_process/numbers/width == 4; shot"
```

`Pixel` has:

| | |
| --- | --- |
| `color` | as the display gets it, from 0 to 1 |
| `spot`, `size` | where it is and how large the picture is, in points. Every picture is 1080 points high |
| `depth`, `place`, `normal` | metres to the camera, where it is in the world, how the face is turned. In the sky `depth` is 1000000 and `normal` zero |
| `eye` | the direction to the camera |
| `metres`, `pixel` | metres that a point covers there, and points that a pixel covers |
| `my`, `time` | your numbers, at most 16, and the seconds of the game |

- `near(at, vec2f(4.0, 0.0))` is the `Pixel` four points to the right, `y` goes down. It reaches 64 points
  from the pixel that is drawn, also if you call it with what it gave.
- `outline(at, 3.0)` is how much of a line lies here: around whatever stands before something else, and
  along each clear fold, such as the corner of a box. 0 is no line. Faces that meet at less than 45 degrees have none
  between them, so a round thing stays clean.
- A length in points looks the same in a small `shot` and on a large display. Let a pattern finer than `at.pixel` fade.
- It comes after light, `bloom` and `lut`, and before `smoothing`, which so takes the steps out of your lines too. If it
  reads depth, `smoothing` is `best` unless the sky says otherwise. If you switch such a function on in play, in a scene
  without a map, write `smoothing = "best"` in the sky, or the first picture with it waits for the compiler.
- Dots that stay on the glass seem to swim when the camera moves. Take `at.place / at.metres` for a pattern that goes along.
- The same in `shot`, `film`, a replay and the window. `shot --view` of the whole level, `passes` and pictures in the
  picture do not have it. A flat game has it over its world and below what `draw` writes, with `color` alone: there is no
  depth.
- Glass, water and smoke have no depth of their own: `outline` goes around what is behind them. `place` and `normal` are
  those of the face, without its bumps.
- While it reads depth, `sky.upscale` in the window rests and the picture is only enlarged. The log says so.
  A `shot --settled` has no smoothing after the function, so its lines have small steps.
- `numbers` and `shader` change in play as often as you like, also from code: `world.get_mut::<PostProcess>(it)`. Each
  function is compiled while the game loads. One picture has one: to mix two, call both in one file.
- It may take 4096 operations. `near` counts 32, or 128 if the file reads depth, so `outline` takes about 1400. Loops are
  not there. `agentengine check` tells every mistake with its line, and `reload` shows an edit.
- For light on one surface use a [surface function](own-surface.md), and for film grain, `bloom` and color tables the
  [sky](film-look.md).
