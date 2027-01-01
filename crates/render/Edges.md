# Dark corners and smooth edges

```rust,ignore
view.environment.occlusion = Some(Occlusion { radius: 0.5, strength: 1., quality: OcclusionQuality::Medium });
renderer.set_quality(Quality { samples: 4, smoothing: Smoothing::Best, ..quality });
```

Both are off by default, and then nothing of them is made. In a game they are `occlusion` and `smoothing` of the `sky`.
Load a view with them before `finish_loading`, or the first picture is a Fault.

## Occlusion

Less light from everywhere (`ambient` and the reflection of the sky) in corners and where things touch. It is taken
away while a material is lit, so the sun, lamps, glow, fog and the sky keep their light, and what blends keeps all of it
where it is in front of what was measured. A bright surface gets less dark than a black one, because light goes back and
forth between bright walls.

- The light of a material needs the answer before there is any depth. So the solid scene is drawn once more at half the
  size, only its depth and with one sample. That takes 0.04 ms: most surfaces have no pixel shader there.
- `occlusion.wgsl` makes smaller and smaller pictures of the distance, finds the horizon to both sides in 1, 2 or 3
  slices, and takes the mean over 4 by 4 pixels of the same surface. Each of the 16 looks in other directions, so the
  mean has no grain, and nothing in it depends on the time.
- `include/seen.wgsl` enlarges the result for each pixel from the four that lie on its own surface.
- `radius` is in metres and never more than a quarter of the picture. So far away that it has less than 7 pixels the
  dark gets weaker, and below 2 pixels there is none. An enlarged part of a picture (`shot --around`, `--crop`) has a
  smaller radius too, and hardly any dark. Judge it in a large whole picture: `shot --size 2560x1440`.
- With a tone (`Range::Scene`) nothing outside of the picture darkens what is inside. Without one, open ground has a dark
  rim of some 10 rows where it reaches the edge of the picture, with a narrow lens above all. The contact shadow of a
  game without `occlusion` has the same. Pictures without a tone stay as they always were.
- A shader with `lighting.wgsl` or `soft.wgsl` needs nothing for it. One that moves or cuts its surface must do so in
  its own shadow (`shadow=own`), which draws the depth too. `shadow=cut` also needs the entries `vs_cut` and `fs_cut`, which leaves
  out the holes. One that works out its light alone can read
  `ambient_seen()`, inside `if OCCLUDED != 0u`.

## Smoothing

| `Smoothing`, samples | Error | Crawling | Holes | Lines | ms |
|---|---|---|---|---|---|
| `Samples`, 1: `none` in a game | 4.8 | 5.9 | 7.9 | 5.3 | 0 |
| `Picture`, 1: `soft` | 3.7 | 4.0 | 6.4 | 0.6 | 0.5 |
| `Samples`, 4: `samples`, as before | 3.1 | 2.9 | 7.9 | 1.3 | 1.2 |
| `Best`, 4: `best` | 3.1 | 2.9 | 6.0 | 1.3 | 1.6 |

The first two columns are a room with torches from a camera that moves: the mean error of a pixel (of 255) against a
picture with 16 times the pixels, and how much this error changes from one picture to the next. Then the same error for
a fence that is an image with holes, and for thin lines before the sky. The time is about what 1920 x 1080 takes
more than the first line, on an Apple M5 Pro.

- `smooth.wgsl` works on the finished picture. It finds the steps in it, follows each to both of its ends, and mixes the
  neighbours by the part of the pixel that a straight line would cut off. All other pixels keep every bit. The interface
  is drawn later and flat games do not come here, so text and pixels stay sharp.
- `Best` with four samples cuts the holes of a model and of a scene material (`cut`) out for each sample, even in
  the wind. It leaves alone the steps that the samples have smoothed already. Near the camera each sample tests
  the alpha against the cut. Far away a pixel covers many leaves and holes, and the mean alpha of the smaller
  images decides how many samples to keep. For this use a mask with solid leaves, clear gaps and mipmaps.
  The shadow keeps its own single sample. This adds three alpha reads per pixel of a scene cutout. Other
  materials and smoothing settings keep their cost.
- To spend less on foliage, compare `view.environment.fast_cutouts = true` with the same camera
  moving slowly in both directions. Games set `sky.fast_cutouts`. The four reads of alpha share
  one mip level from the geometric mean of the screen derivatives in texels. The smaller derivative
  counts for at least a quarter of the larger. Colour and surface maps keep anisotropic filtering.
  The lower cost can come with thinner leaves at a grazing angle. Leave it off when quality wins.
- The holes of a surface function (`look.cut`) get the same. Where an edge can run through a pixel, the function is asked
  for each sample, and elsewhere once.
- A shader of your own with `shadow=own` can keep just `fs` or also provide `fs_held` returning a
  `@builtin(sample_mask)` alongside its color. Only `Best` with four samples chooses that entry point. The
  scene material uses [cut.wgsl](../gpu/shaders/include/cut.wgsl) for both fixed and swaying surfaces.
  `cargo test -p agentengine-game --lib motion::pan:: -- --nocapture` compares a slow pan with a larger picture,
  checking the area of the cutouts, crawling and the contrast between neighbours.

## A smaller scene on a large display

A game can use `sky.render_height = 1080` to draw a 1920 by 1080 world for a 3840 by 2160
window. It is an upper bound. Zero leaves the display size alone. Set the player preference to
override it. See [Player](../../docs/Player.md).

A game with a positive ceiling or an explicit render height preference prepares the enlargement
pipeline with its first 3D view. If a game offers the choice but starts at native size, return
`render_height: Some(0)` in `Game::preferences` from the start. Games that leave both settings
unset avoid the extra pipeline. A smaller main scene keeps the original projection.

After tone mapping and smoothing, [the filter](../gpu/shaders/enlarge.wgsl) looks along the row
and column through each display pixel. As in the spatial pass of
[FSR 1](https://gpuopen.com/fidelityfx-superresolution/), it separates nearby edges where brightness
stops rising and starts falling, or the reverse. It estimates how much of the pixel lies on each
side of an edge and mixes the four nearest colours in those proportions. The mix cannot overshoot
at a dark branch against a bright sky. There is no sharpening. Text, menus and sprites then draw
at display size. An offscreen crop or `shot --fine 16` bypasses this path. A normal full shot uses
this spatial filter when enlarged, even with temporal upscaling enabled for play.

On one Apple M5 Pro we enlarged the [slow pan](../game/src/motion/pan.rs) from 128 by 64 and
170 by 85 to 256 by 128 with `Samples` and `Best`. Against a 1024 by 512 reference, mean colour
error fell from 16.11 of 255 with the cubic filter to 14.04. Most of the gain came from the
chequered pattern. Nearby cutouts and thin rails had less error but crawled slightly more.
Distant cutouts had slightly more error and crawling.
Run `cargo test -p agentengine-render --lib renderer::enlarge:: -- --nocapture` for a small pan
of a slanted edge with known coverage.

A renderer used on its own calls `prepare_enlargement` before `finish_loading`. Record the scene
and call `enlarge` on a different, single-sample Rgba8Unorm attachment. No earlier frame is read.
The lower resolution can lose thin features. Measure the whole pass and inspect a slow pan before
choosing a ceiling.

## Temporal upscaling

With `sky.upscale = "fsr"` or `"metalfx"`, a smaller player view is built from several pictures. Set
`Preferences::upscale` to override the sky. The default is off, and both cost more than drawing at full
size [in the scenes measured](../../docs/recipes/temporal-upscaling.md). An ordinary picture, film
or replay has no previous view. [A settled shot](../../docs/recipes/temporal-upscaling.md)
starts a separate sequence at one instant. A crop takes its pixels after reconstruction.

Use one sample and `Quality::size` for the scene, `Temporal::output` for the display. Load
that view before `finish_loading`. Keep the token from `Renderer::recorded_motion` before
recording another view and call `presented` only after successful submission and presentation.
A missed frame, resize, camera change, cut or load restarts the sequence. Set `Temporal::cut`
on a discontinuity and `seconds` to the elapsed time. Inspect `Renderer::upscale` for the
method and sample count. Without the card, the memory or the build for a method, `used` is None,
the picture is only enlarged from its one sample, and `take_upscale_warning` says why once. Leave
out `temporal` from then on for four samples. A window that can grow beyond its limit later needs
both kinds of view loaded, the temporal one at any small size.

The camera shifts by a fraction of a scene pixel. Motion excludes that shift. Built-in surface
maps sample one mip level finer, including cutouts. The resolver reads linear colour, reversed
depth, motion and [two masks](Motion.md#reading-a-pixel). The lens, focus, motion blur and bloom
use the display dimensions. Four writable textures per compute
stage suffice. Cards without texture atomics use a storage buffer for previous depth and copy
its padded rows to a texture before depth clipping.

These choices came from two scenes at 360 to 540 lines, with the mean error of 255 against 16 samples:

- **Masks.** The past is rejected only where it was hidden for a whole pixel around, FSR keeps a
  tenth of it even there, and locks on thin lines only fear what blends. Before, rails and leaves
  never settled. A still yard fell from 2.75 to below 1.2.
- **Rounding.** Some cards cut off what a half cannot hold. The history lost light in every picture.
  A still hall fell from 1.77 to 1.42.
- **Exposure.** FSR gets that of the picture, so the result does not depend on how bright the world is.
- **Mip levels.** One finer. On a floor with fine grain it had 3.73, none 4.40, and more changed nothing.
- **No sharpening.** At half strength the yard rose from 0.97 to 1.20 and shimmered more.

- **Clear glass.** A pane that hides less than half [keeps the motion behind it](Motion.md). Behind one
  that moved, the error of FSR fell from 5.70 to 4.77. Four samples have 3.00.

Four samples enlarged in space have 1.39 in the hall and 1.30 in the yard. In a moving view of the
hall they stay ahead, with 1.39 against 1.93, and FSR takes longer on the card.

A bright lamp has a coloured rim, since the pixel on its edge mixes light before the tone curve makes
the lamp pale. Taking colour from bright light before FSR and giving it back later cured that, but
wires before a bright sky got worse, from 0.26 to 0.44. No limit tells a lamp from such a sky.

`Method::MetalFx` runs MetalFX on a Mac with macOS 14. Every size of the scene and display compiles for
almost a second, so load each view that uses it. A size that comes later is only enlarged, as is a view
whose recording never reached the card. With the same scenes it has 1.49 and 1.11 at rest and 1.88 and 1.44
in a pan, where four samples have 1.39 and 1.30. It crawls less: with 0.3 pixels for each picture, the 99th
percentile of the change that 16 samples do not have is 38 on a lattice mast, against 89.

MetalFX sharpens brightness more than colour, also with perfect depth, vectors and jitter. Thin dark lines
before a bright sky came out too dark, and teal in motion. So `display.wgsl` takes only the share of sky
and line from MetalFX and their colours from the scene, where all near the sky is much darker. On the mast the
error in a pan fell from 5.13 to 3.67. At rest it flickers more, with a 99th percentile of 19 instead of 7.
Other exposures, masks and ranges of colour did not cure it.

## Earlier smoothing experiments

- **Wider highlights where the normal turns within a pixel** made metal white and doubled the error (24 instead of 11 on
  a rough plate). Smoothing the finished picture calms glints better.
- **Sharpening** adds error and crawling. Nothing here blurs, so there is nothing to bring back.
- **The mean of several pictures in time** would need to know how each figure, particle and leaf has moved, and leaves a
  trail where it does not. A picture would also depend on those before it, while here equal states give equal pictures.
  One picture that stands still can have it all the same: `shot --fine 16` takes the mean of 16 pictures of one moment,
  each a part of a pixel beside the others.
