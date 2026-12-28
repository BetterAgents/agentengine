# Keeping fine relief when a model changes detail

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · Metal · 1920 × 1080 · Rust 1.100.1 release

**The shaded setting keeps the small bumps and shadows on the uneven
surface.** Whole GPU time at the 95th percentile fell from 9.55 to
6.94 ms in the hall (27.35%) and from 9.65 to 9.28 ms on the uneven
surface (3.8%). The two models benefit very differently. On the uneven
surface, much of the speedup from the local one-pixel rule came from
flattening visible relief.

The default now uses the row marked **Normals × 0.5** for the camera
and every shadow map. That limits the combined change of normals to
two projected pixels. On the uneven surface the RMS difference from
full detail fell from 2.988 to 0.403 on a scale of 0 to 255.

## What the two errors measure

The [first comparison](2026-12-28-model-pages.md) limited the local error to
one pixel. That test already included normals. It weighted a change in the
normal by half the square root of one triangle's area. Many small faces can
each pass that test while a whole patch loses its grain in the light.

The additional test measures the change across a piece. For each face,
multiply the squared difference between interpolated normals by the face
area, then sum and take the square root. Use the larger result from the two
directions between the original and the reduced surface. Project it at the
scale of each view, including the shadow views. The tables show the factor
applied to this length before testing it against one pixel. A separate
one-pixel local test still applies. The half-pixel row changes the local
limit alone. The whole-model row uses the usual whole levels.

## Time and memory

Three runs of 100 poses per variant used the same ground, materials and
two sun maps on an idle machine. Each run followed 120 warm-up pictures.
The first comparison varied the order of the whole model, both local
limits and the full normal weight. Two further sets of runs each tried
a lighter weight, reversing the model order in the middle run.
For each count and memory measurement, sort the 100 values and take the
50th. The shadow column includes both sun maps. Mesh memory includes
the distant versions. One MB is a million bytes. The last column is the
median of the three 95th percentiles of whole GPU time, in milliseconds.

| Model | Limit | Camera triangles | Shadow triangles | Mesh MB | Whole GPU |
| --- | --- | ---: | ---: | ---: | ---: |
| Hall | Whole | 5,000,013 | 10,000,024 | 230.90 | 9.554 |
| Hall | Local 1 px | 645,263 | 1,270,024 | 465.69 | 6.600 |
| Hall | Local ½ px | 722,013 | 1,411,024 | 465.69 | 6.862 |
| Hall | Normals × 1 | 872,013 | 1,684,024 | 465.69 | 7.437 |
| Hall | Normals × 0.5 | 746,763 | 1,404,274 | 465.69 | 6.941 |
| Hall | Normals × 0.25 | 653,263 | 1,294,774 | 465.69 | 6.650 |
| Uneven | Whole | 1,048,589 | 2,097,176 | 50.78 | 9.648 |
| Uneven | Local 1 px | 229,485 | 363,952 | 48.62 | 6.664 |
| Uneven | Local ½ px | 340,235 | 572,470 | 48.62 | 8.948 |
| Uneven | Normals × 1 | 804,309 | 1,263,044 | 48.62 | 9.412 |
| Uneven | Normals × 0.5 | 739,055 | 986,026 | 48.62 | 9.279 |
| Uneven | Normals × 0.25 | 404,735 | 660,740 | 48.62 | 9.107 |

The three numbered columns show each run's 95th percentile for the whole GPU
picture, including selection. The other times are medians of the three
95th percentiles. Each pass was measured separately, so the columns do
not add up. Elapsed includes CPU preparation and waiting for the result.
All times are in milliseconds.

| Model | Limit | Selection | Shadows | Solid | GPU 1 | GPU 2 | GPU 3 | Elapsed |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Hall | Whole | — | 1.386 | 6.803 | 9.532 | 9.554 | 9.567 | 10.078 |
| Hall | Local 1 px | 0.367 | 0.519 | 4.276 | 6.593 | 6.600 | 6.606 | 7.179 |
| Hall | Local ½ px | 0.397 | 0.555 | 4.479 | 6.870 | 6.862 | 6.853 | 7.433 |
| Hall | Normals × 1 | 0.470 | 0.637 | 4.889 | 7.443 | 7.422 | 7.437 | 8.065 |
| Hall | Normals × 0.5 | 0.406 | 0.570 | 4.531 | 6.937 | 6.941 | 6.961 | 7.544 |
| Hall | Normals × 0.25 | 0.373 | 0.526 | 4.316 | 6.650 | 6.649 | 6.660 | 7.237 |
| Uneven | Whole | — | 0.507 | 7.719 | 9.625 | 9.663 | 9.648 | 10.155 |
| Uneven | Local 1 px | 0.006 | 0.238 | 4.888 | 6.664 | 6.749 | 6.637 | 7.296 |
| Uneven | Local ½ px | 0.006 | 0.335 | 6.960 | 8.904 | 8.948 | 8.948 | 9.563 |
| Uneven | Normals × 1 | 0.005 | 0.467 | 7.464 | 9.412 | 9.407 | 9.437 | 10.051 |
| Uneven | Normals × 0.5 | 0.006 | 0.409 | 7.398 | 9.279 | 9.290 | 9.275 | 9.902 |
| Uneven | Normals × 0.25 | 0.006 | 0.369 | 7.219 | 9.129 | 9.078 | 9.107 | 9.714 |

## How the pictures changed

Compare every RGB channel on a scale of 0 to 255 with the full model at
the same pose. The mean absolute error and root mean square (RMS) pool
all 100 pictures. The 95th percentile is across per-picture RMS values.
The peak is the largest change of any one channel. Separate runs saved
the pictures, outside the timing measurements.

For a close look, take the pose with the highest RMS under the original
one-pixel rule and find its 160 × 90 rectangle with the most squared error.
Keep the very same rectangles for every row. Their top left corners are
(1325, 502) in hall pose 81 and (508, 176) in uneven pose 67, counting
poses from one and pixels from zero. The last column is RMS in that window.

| Model | Limit | Mean absolute | RMS | RMS p95 | Peak | Window RMS |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Hall | Whole | 0 | 0 | 0 | 0 | 0 |
| Hall | Local 1 px | 0.090 | 0.434 | 0.508 | 89 | 2.336 |
| Hall | Local ½ px | 0.054 | 0.317 | 0.368 | 77 | 0.609 |
| Hall | Normals × 1 | 0.039 | 0.226 | 0.246 | 52 | 0.341 |
| Hall | Normals × 0.5 | 0.060 | 0.306 | 0.337 | 70 | 0.609 |
| Hall | Normals × 0.25 | 0.088 | 0.409 | 0.482 | 88 | 0.845 |
| Uneven | Whole | 0 | 0 | 0 | 0 | 0 |
| Uneven | Local 1 px | 0.978 | 2.988 | 4.125 | 89 | 8.017 |
| Uneven | Local ½ px | 0.417 | 1.818 | 2.179 | 75 | 3.005 |
| Uneven | Normals × 1 | 0.007 | 0.125 | 0.152 | 26 | 0.000 |
| Uneven | Normals × 0.5 | 0.041 | 0.403 | 0.742 | 53 | 0.219 |
| Uneven | Normals × 0.25 | 0.261 | 1.367 | 1.787 | 75 | 0.884 |

## Motion

The camera moved 1.5 m toward the uneven surface over 60 pictures,
through the area of the largest original error. Subtract the full model's
RGB channels at the same camera pose from each picture. Measure the absolute
change of that signed error from each picture to the next. This removes
the change seen during the same movement at full detail.

A switch here means the camera or shadow triangle count changed. Two
changes that cancel in the count can go undetected. The next three
columns give mean channel changes for all pairs, pairs with a switch
and those without. The block column is the highest mean in any 16 × 16
block, including partial blocks at the edge. The final column counts
changes above 12 out of 367,027,200 channel comparisons.

| Limit | Switches in 59 pairs | All | With switch | Without | Worst block | Above 12 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Local 1 px | 38 | 1.0610 | 1.0675 | 1.0492 | 9.5495 | 1,860,261 |
| Local ½ px | 44 | 0.5257 | 0.5248 | 0.5284 | 5.1042 | 505,072 |
| Normals × 1 | 17 | 0.0103 | 0.0103 | 0.0103 | 1.0247 | 2 |
| Normals × 0.5 | 20 | 0.0409 | 0.0409 | 0.0409 | 1.8633 | 567 |
| Normals × 0.25 | 28 | 0.1472 | 0.1478 | 0.1466 | 4.2474 | 44,543 |

With the chosen weight, the average change was the same to four decimal
places on pairs with and without switches. The fine grain and shadow boundaries
remained visible in the original close-up. On the farther views some
differences remain. At the new worst pose, the first one, the 160 × 90
window with the most squared error had RMS 4.358.

A weight of 0.25 saved another 0.17 ms on the uneven surface. Its worst
pose was the sixteenth. There the most affected window had RMS 7.370 and
some patches lost their texture. Changes above 12 during the approach
were also much more frequent. The full weight had less error again,
at a cost of 0.50 ms in the hall and 0.13 ms on the uneven surface
compared with the chosen weight.

## Reproduce

Build the example in release mode. These commands time the uneven surface
with its usual levels and then with pieces. Substitute `hall` for `scan`
in both places to measure the hall.

```sh
cargo build --release -p agentengine-game --example world_walk
target/release/examples/world_walk town --map --focus scan --scan default
target/release/examples/world_walk town --map --focus scan --scan pieces --piece-detail shaded
```

Use `pixel` or `half` for the local limits, and `--scan full` for the
reference. Add `--pictures FOLDER` for images, with a fresh directory per
run. For the movement use `--focus approach` with the same scan choices.
The trials used the same shader. To repeat the other two normal weights,
change the second number for `PieceDetail::Shaded` in
[segments.rs](../../crates/render/src/renderer/world/segments.rs) to 1.0
or 0.25 and rebuild. See [Models.md](../../crates/assets/Models.md#large-models)
for the settings available to games.
