# Choosing detail inside large models

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · Metal · 1920 × 1080 · Rust 1.100.1 release

**Use pieces for the hall and the ordinary model for the uneven surface.**
In the hall, the 95th percentile for a complete picture on the GPU fell from
9.55 to 7.26 ms. The cost was another 235 MB of resident mesh buffers, mostly
space for four index lists. On the uneven surface the ordinary model kept
the exact picture and gave the best 95th percentile in the final run.

## What was measured

The two models are from the [town walk](2026-12-28-world-walks.md). Each run
isolates one model with its ground, materials, daylight and both sun maps.
The camera crosses the same 100 poses in each mode. A timed run warms up
for 120 pictures after loading. The GPU interval `whole` includes the draw
passes, selection and postprocessing. Elapsed time includes the CPU and
waiting for the picture. The columns are independent 95th percentiles in
milliseconds. Some runs shared the machine with compilation.

| Model | Levels | Selection | Shadows | Solid | Whole GPU | Elapsed |
|---|---|---:|---:|---:|---:|---:|
| Hall | Full | — | 1.404 | 6.804 | 9.541 | 10.058 |
| Hall | Default | — | 1.388 | 6.802 | 9.549 | 10.285 |
| Hall | Halves | — | 1.501 | 6.854 | 9.713 | 10.951 |
| Hall | Pieces | 0.389 | 0.552 | 4.727 | 7.255 | 9.016 |
| Uneven | Full | — | 0.587 | 8.349 | 10.334 | 11.566 |
| Uneven | Default | — | 0.507 | 7.663 | 9.590 | 10.265 |
| Uneven | Halves | — | 0.574 | 9.380 | 12.049 | 12.742 |
| Uneven | Pieces | 0.025 | 0.826 | 10.070 | 14.103 | 15.188 |

The triangle counts below are medians, including the ground. Shadows count
both maps. Mesh bytes include the resident distant representations, even
when the nearest level covers the picture. Full detail also prevents the
distant cooker from using a cheaper level. MB means one million bytes.

| Model | Levels | Camera triangles | Shadow triangles | Mesh MB | Mean absolute error | RMS error |
|---|---|---:|---:|---:|---:|---:|
| Hall | Full | 5,000,013 | 10,000,024 | 661.12 | 0 | 0 |
| Hall | Default | 5,000,013 | 10,000,024 | 230.90 | 0 | 0 |
| Hall | Halves | 5,000,013 | 10,000,024 | 553.09 | 0 | 0 |
| Hall | Pieces | 645,263 | 1,177,024 | 465.69 | 0.090 | 0.434 |
| Uneven | Full | 1,048,589 | 2,097,176 | 52.97 | 0 | 0 |
| Uneven | Default | 1,048,589 | 2,097,176 | 50.78 | 0 | 0 |
| Uneven | Halves | 262,157 | 524,312 | 77.86 | 0.398 | 1.812 |
| Uneven | Pieces | 229,485 | 358,438 | 48.62 | 0.978 | 2.988 |

Separate runs saved all 100 pictures. Errors compare corresponding RGB
bytes against full detail, on a scale of 0 to 255. RMS is the square root
of the mean squared difference across all channels, pixels and poses. The
largest individual difference with pieces was 89 in each model. The 95th
percentile of per-picture RMS error was 0.508 in the hall and 4.125 on the
uneven surface. Fewer triangles alone predicted neither time nor image error.

## Packing the selected indices

Three paired runs compared drawing one command per piece with packing one
list per material range and view. Both used the same selection. The order
of the two runs was reversed for the middle pair. Each entry gives the
95th percentile of whole GPU time in milliseconds.

| Model | Commands | Pair 1 | Pair 2 | Pair 3 |
|---|---|---:|---:|---:|
| Hall | Individual | 15.77 | 14.12 | 15.55 |
| Hall | Packed | 8.74 | 6.87 | 6.77 |
| Uneven | Individual | 8.99 | 11.50 | 12.82 |
| Uneven | Packed | 12.70 | 12.72 | 7.22 |

All 200 views matched byte for byte across the two command paths. The
hall benefited in every pair. On the smaller mesh the direction changed
across runs. The renderer packs meshes from 1,024 pieces on, a threshold
between the two examples. In the hall the pages uploaded 218,190,240 bytes.
Together with the reusable output lists, counts and offsets they held
458,231,792 bytes. An additional copy can use the individual commands.

## Reproduce

Run each combination of `hall` or `scan` and `full`, `default`, `halves` or
`pieces`. For example, from the repository root with a build turn available,

```sh
cargo build --release -p agentengine-game --example world_walk
target/release/examples/world_walk town --map --focus hall --hall pieces
target/release/examples/world_walk town --map --focus scan --scan default
```

Add `--pictures FOLDER` to save images in a separate run. Use a different
folder per combination. Match pictures by tick. The command comparison
was a development experiment. The shipped renderer chooses the path from
the directory and the device limits.
