# Choosing detail inside large models

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · Metal · 1920 × 1080 · Rust 1.100.1 release

**Choosing detail per piece reduced the 95th percentile of whole GPU
time by 31% on both models.** The hall went from 9.55 to 6.58 ms at a cost
of 235 MB more mesh memory than the default. The uneven surface went from
9.63 to 6.66 ms and used 2 MB less. The default reproduced the full-detail
images exactly. Pieces introduced more visible error on the uneven surface.

The piece runs below used one pixel of local error (`--piece-detail pixel`). That
made the small bumps on the uneven surface look flat. The [shading comparison](2026-12-28-model-shading.md)
measures the stricter default and the difference during a slow approach.

## What was measured

The two models are from the [town walk](2026-12-28-world-walks.md). Each run
isolates one model with its ground, materials, daylight and both sun maps.
The camera crosses the same 100 poses in each mode. A timed run warms up
for 120 pictures after loading. The GPU interval `whole` includes the draw
passes, selection and postprocessing. Elapsed time includes the CPU and
waiting for the picture. All timed runs here used an idle machine with
other builds and virtual machines stopped.

## Complete pictures

Each number is the median of three runs. Each run contributes its 95th
percentile across the 100 poses. The GPU passes and elapsed times are
measured independently in milliseconds.

| Model | Levels | Selection | Shadows | Solid | Whole GPU | Elapsed |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Hall | Full | — | 1.392 | 6.801 | 9.543 | 10.040 |
| Hall | Default | — | 1.394 | 6.802 | 9.549 | 10.117 |
| Hall | Halves | — | 1.387 | 6.817 | 9.536 | 10.030 |
| Hall | Pieces | 0.369 | 0.519 | 4.260 | 6.577 | 7.149 |
| Uneven | Full | — | 0.508 | 7.728 | 9.651 | 10.148 |
| Uneven | Default | — | 0.510 | 7.713 | 9.632 | 10.146 |
| Uneven | Halves | — | 0.509 | 7.675 | 10.267 | 10.752 |
| Uneven | Pieces | 0.005 | 0.236 | 4.884 | 6.661 | 7.289 |

Each run used a different order. The third column gives the median
GPU time over the 100 pictures in each run, as the median of those
three values and their range. The next three columns are the individual
95th percentiles of whole GPU time. The last column gives the range of
the three 95th percentiles for elapsed time. All times are in ms.

| Model | Levels | GPU median [range] | Run 1 | Run 2 | Run 3 | Elapsed range |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Hall | Full | 8.650 [8.647–8.674] | 9.568 | 9.543 | 9.528 | 10.023–10.074 |
| Hall | Default | 8.666 [8.652–8.732] | 9.539 | 9.564 | 9.549 | 10.051–10.140 |
| Hall | Halves | 8.638 [8.622–8.644] | 9.545 | 9.526 | 9.536 | 10.014–10.072 |
| Hall | Pieces | 5.678 [5.670–5.678] | 6.577 | 6.575 | 6.599 | 7.144–7.178 |
| Uneven | Full | 5.531 [5.525–5.539] | 9.652 | 9.584 | 9.651 | 10.076–10.378 |
| Uneven | Default | 5.534 [5.530–5.550] | 9.632 | 9.672 | 9.594 | 10.075–10.154 |
| Uneven | Halves | 3.542 [3.541–3.610] | 10.267 | 10.246 | 10.269 | 10.748–10.769 |
| Uneven | Pieces | 3.337 [3.332–3.356] | 6.661 | 6.678 | 6.650 | 7.277–7.335 |

## Geometry and image error

Counts include the ground and both sun maps. They are medians across
the 100 poses. Mesh bytes include the resident distant representations,
even when near geometry fills the view. Full detail also prevents the
distant cooker from using a cheaper level. One MB is one million bytes.

| Model | Levels | Camera triangles | Shadow triangles | Mesh MB | Mean absolute error | RMS error |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Hall | Full | 5,000,013 | 10,000,024 | 661.12 | 0 | 0 |
| Hall | Default | 5,000,013 | 10,000,024 | 230.90 | 0 | 0 |
| Hall | Halves | 5,000,013 | 10,000,024 | 553.09 | 0 | 0 |
| Hall | Pieces | 645,263 | 1,270,024 | 465.69 | 0.090 | 0.434 |
| Uneven | Full | 1,048,589 | 2,097,176 | 52.97 | 0 | 0 |
| Uneven | Default | 1,048,589 | 2,097,176 | 50.78 | 0 | 0 |
| Uneven | Halves | 262,157 | 524,312 | 77.86 | 0.398 | 1.812 |
| Uneven | Pieces | 229,485 | 363,952 | 48.62 | 0.978 | 2.988 |

Separate runs saved all 100 pictures. Errors compare corresponding RGB
bytes against full detail, on a scale of 0 to 255. RMS is the square root
of the mean squared difference across every channel, pixel and pose. The
largest individual difference with pieces was 89 in each model. The 95th
percentile of per-picture RMS error was 0.508 in the hall and 4.125 on the
uneven surface.

## Packing the selected indices

Each pair used the same piece selection. One version drew each piece
separately. The other packed one list per material range and view.
The order of the two versions reversed in the middle pair. All 200 views
matched byte for byte. Times are the 95th percentile of whole GPU time,
in milliseconds.

| Model | Commands | Pair 1 | Pair 2 | Pair 3 | Median | Mesh MB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Hall | Individual | 6.647 | 6.647 | 6.659 | 6.647 | 225.65 |
| Hall | Packed | 6.577 | 6.575 | 6.599 | 6.577 | 465.69 |
| Uneven | Individual | 6.661 | 6.678 | 6.650 | 6.661 | 48.62 |
| Uneven | Packed | 6.594 | 6.545 | 6.624 | 6.594 | 98.96 |

Packing saved similar amounts of GPU time on the two models. The effect on
elapsed time differed. In the hall, packing reduced the median of the three
95th percentiles from 8.301 to 7.149 ms. On the uneven surface, it saved
0.184 ms (7.289 to 7.105 ms) while more than doubling mesh memory.
The renderer packs from 1,024 pieces on, a threshold between these examples.
That keeps the larger elapsed time saving and avoids a 50 MB allocation on
the smaller mesh. These two measurements cannot identify an optimal cutoff.

In the hall the pages uploaded 218,190,240 bytes. Together with the reusable
output lists, counts and offsets they held 458,231,792 bytes. An additional
copy can use individual commands.

## Reproduce

Run each combination of `hall` or `scan` and `full`, `default`, `halves` or
`pieces`. For example, from the repository root with a build turn available,

```sh
cargo build --release -p agentengine-game --example world_walk
target/release/examples/world_walk town --map --focus hall --hall pieces --piece-detail pixel
target/release/examples/world_walk town --map --focus scan --scan pieces --piece-detail pixel
```

Add `--pictures FOLDER` to save images in a separate run. Use a different
folder per combination. Match pictures by tick. The command comparison
was a development experiment. The shipped renderer chooses the path from
the directory and the device limits.
