# Streaming the plain and the town

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · macOS 27.2.1 · Metal ·
1920 × 1080 · Rust 1.100.1 release

At 60 simulation ticks per second, neither route waited for a cell
after setup. Two timing goals were missed. On the plain, preparing a picture
ran over budget at the 95th percentile. In town, the extra time for
a step with a cell change exceeded 4 ms at the 99th percentile.
The first response time without a map remains unsettled.

**Note on picture timing.** The 19.853 ms below is for a picture roughly
once a second. Sleeping between samples can slow the processor. The
[frame measurements](2026-12-28-walk-frame-times.md) check its speed,
draw every tick and measure submissions in a separate window run.

## Results

| Test | Goal | Result | Verdict |
| --- | --- | --- | --- |
| Same state with one, 18 and delayed workers | Every tick equal | 50,747 plain and 24,927 town hashes matched in all three runs | Met |
| Same pictures with and without visibility tests | Byte for byte | 906 plain and 475 town PNGs matched | Met |
| Extra step time at p99 when cells change | At most 4 ms | Plain +3.134 ms, town +5.933 ms at 60 Hz | Met on plain, **missed in town** |
| Cell waits while sprinting at 12 m/s | None | Zero in 31,500 plain and 4,150 town sprint ticks at 60 Hz | Met |
| Picture work on the plain | p95 below 16.6 ms, maximum at most 33 ms | 19.853 ms and 24.820 ms at 60 Hz | **Missed p95**, met maximum |
| Process memory on crossing 20 against 10 | At most 3% more | 1,802.3 to 1,805.2 MB (+0.16%) | Met |
| Save of 16 km² with 1,000 changes | Below 5 MB | 416,886 bytes, all 1,000 changes seen again | Met |
| Visible edit of a cell | At most 20 ms extra | Median 4,794 ms faster on the plain and 59 ms faster in town. Every edit was faster. | Met |
| Scene without a map | Same state and pictures, time within `pace` noise | State after 100 measured ticks and 8 picture hashes matched. Tick and picture times within noise, first response +2.4% against 1.4% noise | **First response unsettled** |

For step and picture times the table uses the runs at 60 Hz.
These walks draw about one exact picture a second. This measures
work at sampled poses. We did not measure the frame rate of a running
window. We also ran the same walks as fast as possible. On the plain
that brought picture work down to 12.570 ms at p95 but left 130 steps
waiting for cells.

## Method

We used [the original two walks](2026-12-28-world-walks.md), seed 7. The
plain covers 4 × 4 km, with 256 forested tiles and 40 houses. The town has
60 furnished houses, a hall of five million triangles and a surface with
fine relief. Both detailed models use [pieces with the default shading
limit](2026-12-28-model-shading.md). All inputs came from the local disk.
Generating files before each run can warm the file cache.

The release binaries use the engine and example code in `e54a55ea`.
Other builds and the virtual machine were stopped during timing.
All runs use the default worker counts unless stated otherwise.

**Picture work** is the longer of two intervals. CPU time runs from
the start of composition through command recording and submission.
GPU time runs from the first timestamp to the last. The CPU can
prepare the next picture while the GPU finishes the previous one.
We also report the time through the synchronous wait for the GPU and
its timestamps. Both measurements exclude the simulation step.

## Matching the state and the pictures

Each state run wrote a little-endian 64-bit hash after every tick,
including the 46 setup ticks. We ran each walk with one worker in each
pool, then 18, then two. The last run submitted an extra loading job
every 31 ticks. That job slept for a random interval of 1 to 7 ms with
seed 7. We compared the three trace files for each walk byte for byte.
Hashing ran separately from all timing runs.

| Walk | Hashes per run | SHA-256 of the trace |
| --- | ---: | --- |
| Plain | 50,747 | 6d2f2612c62d37208ac4aadc1363b601d1dd905564c71753626343e16b655ff8 |
| Town | 24,927 | 99c6427ac6ca17ee53dafa06185d07c2e8410edbfdc24df8b549f1f31eee1d84 |

With room clipping and solid blockers enabled, all 906 PNGs on the
plain and all 475 in town were byte for byte identical to the captures
with both tests disabled. Each set used the same ticks as the timing
run. Capturing and comparing pictures ran separately from timing.

For each sampled view we also summed the dither positions assigned to
each live square, its distant version and its group of 4 × 4 squares.
All 231,936 combinations of square and view on the plain and all 5,700
in town summed to 16 out of 16. This checks that a version is selected.
It cannot detect a crack in the selected mesh.

In the final build fewer camera triangles were submitted in 719 of 906
views on the plain and 376 of 475 views in town. None submitted more.
The number of shadow triangles matched at every view. These counts
include indirect draws. They come from the separate picture comparisons.
Both runs still use the same frustum tests and levels of detail.

| Walk | Camera triangles, tests off | Camera triangles, tests on | Shadow triangles in either mode |
| --- | ---: | ---: | ---: |
| Plain | 3,146,886,596 | 2,108,231,892 | 1,060,955,684 |
| Town | 381,983,435 | 81,210,983 | 834,606,219 |

The two tests together cut camera triangles by 33.0% on the plain
and 78.7% in town. The [room](2026-12-28-room-visibility.md) and
[depth](2026-12-28-map-visibility.md) measurements isolate their costs.

## What appears at the door

Changing which cells arrive first changes the state. We compared the
earlier schedule in the [visibility tests](2026-12-28-map-visibility.md)
with the nearest-first schedule. Both builds clipped rooms and tested
solid blockers.

Nine of the 906 sampled pictures on the plain changed. Two were at startup.
The other seven were between ticks 15,600 and 15,900. One of the 475
town pictures changed, at the first tick. Other changes in the same build
include the reuse of terrain, material and navigation data.

We compared both builds at the teleport (15,551), when the game
requested the new cells (15,552), one tick before the first deadline
(15,596) and at the deadline (15,597).
The first three pictures matched. Both builds drew the distant ground
and house before the first deadline.

The player landed at X = 770, Z = 125 in square `3_0`. By the sample
at tick 15,660 the nearest-first schedule was already drawing its
detailed version. At 15,840 the camera was entering the house.
The earlier build still showed the sealed wall of the distant model
at the doorway. The new picture showed the open door, table, stools
and dishes. The earlier build first showed the detailed square in a
sample at 15,960.

We then compared all the sampled pictures again after changing how
workers share the work of the nearest cell. This last change kept the
same deadlines. All 1,381 pictures stayed the same.

## Changes while a cell is arriving

The [scene tests](../../crates/scene/tests/scene/map.rs) teleport an
anchor while it holds an object from the departing square. A missing
or broken destination leaves the previous save unchanged. A valid
edit keeps the promised arrival tick and the attachment. A second
test moves one anchor across a boundary on alternating ticks while
another stays far away. It edits a doorway during an arrival, reloads
both sides and restores a save.

The [game tests](../../crates/game/src/session/maps.rs) check a split
arrival through a save, a rewind and a replay. They also distinguish
which cell gets a free slot first from the order in which the game
applies work due on the same tick.
The [network tests](../../crates/game/src/net/tests/maps.rs) cover joining
a map in progress and keeping scenery around the local player.

## Loading and running

The next two tables use the full-speed runs. We timed every step.
We drew the first pose, every 60th tick and each leg end, taking
coincident samples once.
The two initial pictures and first 46 ticks precede the distributions.
A maximum over the sampled pictures can miss a spike between samples.
The percentiles below use rank ⌈p × count⌉. The camera walks at 2 m/s,
sprints at 12 m/s, enters and leaves houses, teleports and returns.
The pose follows the script exactly, independent of collisions.
A [separate measurement](2026-12-28-teleport.md) isolates the queue
during the first 17,600 ticks and records the limits of that change.

| Measure | Plain | Town |
| --- | ---: | ---: |
| Entities on opening | 3 | 3 |
| Read and instantiate (ms) | 32.3 | 29.3 |
| First step (ms) | 1.40 | 1.45 |
| Wait on setup tick 46 (ms) | 110.722 | 3.070 |
| First picture (ms) | 609.7 | 10,367.0 |
| Resident after first step (MB) | 52.6 | 181.7 |
| Resident after second picture (MB) | 682.6 | 4,095.4 |
| Peak process memory (MB) | 1,292.5 | 4,421.6 |
| Largest resident sample at a leg end (MB) | 1,285.7 | 4,370.3 |
| Resident at the end (MB) | 1,285.7 | 2,551.7 |
| Save (bytes) | 311,854 | 990,357 |
| Route ticks | 50,701 | 24,881 |
| Timed pictures | 906 | 475 |
| Peak stream residency (MiB) | 260.17 | 494.77 |
| Peak geometry pages (MiB) | 0.00 | 480.58 |
| Most uploaded for one exact picture (MiB) | 7.87 | 251.66 |

The initial steps run at full speed even for the 60 Hz walk. The first
cell is due on setup tick 46. Its wait is separate from the first step
and from the route. During setup for the paced runs we measured 109.440 ms
waiting on the plain and 3.172 ms in town. Peak process memory includes
construction and saving.

With the [original walks](2026-12-28-world-walks.md) loaded in full,
the first plain step built the whole world and took 9,665 ms. The map
starts with three permanent entities and spreads that work over later
ticks. Peak memory on the plain fell from 12,481 to 1,292 MB. The
complete save fell from 650,016,287 to 311,854 bytes before edits.
In town the peak grew from 4,297 to 4,422 MB. Its first picture took
10.37 s against 7.98 s before. The new run also prepares model pieces
and distant versions. These are whole runs with different workloads,
so the difference cannot be assigned to a single change.

The three MiB rows are maxima over sampled pictures. Resident stream
bytes already include idle cached resources and geometry pages. The
default 768 MiB limit applies to this pool. It excludes per-view buffers,
render targets and worker scratch space. Exact captures wait for uploads
to finish. They can therefore transfer more in one picture than the
2 MiB allowance per picture in a window.

Each entry below gives the median, 95th percentile, 99th percentile
and maximum in milliseconds, in that order.

| Work | Plain | Town |
| --- | ---: | ---: |
| Step | 0.314 / 0.679 / 1.001 / 114.534 | 0.571 / 0.866 / 1.506 / 4.980 |
| Ordinary step | 0.311 / 0.372 / 0.418 / 5.405 | 0.566 / 0.765 / 1.180 / 4.733 |
| Step with a change | 0.832 / 1.343 / 92.970 / 114.534 | 1.389 / 3.357 / 4.104 / 4.980 |
| Step with a change, less logged wait | 0.831 / 1.159 / 1.423 / 6.525 | 1.389 / 3.357 / 4.104 / 4.980 |
| Compose | 0.539 / 0.866 / 1.129 / 1.700 | 1.395 / 1.895 / 2.218 / 2.581 |
| Record | 1.089 / 7.838 / 8.660 / 8.850 | 0.601 / 2.200 / 2.598 / 61.255 |
| Through submission | 1.610 / 8.705 / 9.701 / 10.305 | 2.169 / 3.989 / 4.584 / 63.836 |
| Wait and resolve | 6.498 / 13.152 / 15.624 / 18.163 | 7.056 / 12.298 / 17.984 / 35.555 |
| Picture through wait | 8.412 / 21.196 / 22.983 / 25.578 | 9.463 / 15.397 / 19.738 / 99.391 |
| GPU span | 5.084 / 12.570 / 14.596 / 16.650 | 5.776 / 10.846 / 15.761 / 18.269 |
| Picture work | 5.373 / 12.570 / 14.596 / 16.650 | 5.776 / 10.846 / 15.761 / 63.836 |

## When cells come and go

Steps with an arrival or departure form one set. All other steps in
the same run form the comparison set. We subtract the 99th percentiles
before rounding and include time spent waiting for late jobs. A wait
entry records the time spent collecting work at a scheduled tick,
including any jobs the step itself had to finish.

In the second run each route tick started at its 60 Hz deadline, or as soon
as possible if the game was behind. We drew the same poses.
This gives the workers time corresponding to the speed of the camera.
When the game runs as fast as possible, 45 ticks can pass in much less
than three quarters of a second.

| Walk | Rate | Ordinary ticks | Ticks with changes | Ordinary p99 | Changes p99 | Extra ms | Ticks with waits | Sprint ticks with waits |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain | Full speed | 47,470 | 3,231 | 0.418 | 92.970 | 92.551 | 130 | 125 of 31,500 |
| Plain | 60 Hz | 47,470 | 3,231 | 1.889 | 5.023 | 3.134 | 0 | 0 of 31,500 |
| Town | Full speed | 24,612 | 269 | 1.180 | 4.104 | 2.923 | 0 | 0 of 4,150 |
| Town | 60 Hz | 24,612 | 269 | 5.269 | 11.203 | 5.933 | 0 | 0 of 4,150 |

## Slow steps and pictures

The complete plain walk took 38.90 s at full speed, including loading
and saving, against 846.63 s at 60 Hz. At full speed it spent 11.07 s
collecting late work. At tick 37,377 the game needed square `0_0`.
Preparing the data took 125.86 ms. The step waited 113.58 ms and took
114.53 ms in all. Removing logged waits leaves 1.423 ms at p99 for
changes. The 4 ms goal includes waits, so the accelerated run misses it.

The table below uses **60 Hz simulation ticks**. All times are in
milliseconds. The last columns count samples longer than each interval.
The step rows cover every route tick. The rows for pictures cover the
sampled poses. The combined rows add any synchronous picture to its step,
including the wait to read GPU timestamps.

| Walk | Interval | p95 | p99 | Maximum | Tick | Over 16.7 ms | Over 33 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain | Step | 2.093 | 3.763 | 16.722 | 48,329 | 1 | 0 |
| Plain | Picture work | 19.853 | 23.087 | 24.820 | 23,400 | 130 | 0 |
| Plain | Picture through wait | 33.010 | 37.014 | 38.963 | 40,020 | 853 | 47 |
| Plain | Step and any picture | 2.862 | 21.641 | 40.028 | 40,020 | 865 | 89 |
| Town | Step | 3.639 | 5.466 | 31.648 | 1,395 | 2 | 0 |
| Town | Picture work | 13.564 | 18.151 | 83.786 | 7,300 | 18 | 1 |
| Town | Picture through wait | 24.232 | 27.250 | 112.459 | 7,300 | 319 | 1 |
| Town | Step and any picture | 4.279 | 20.047 | 115.674 | 7,300 | 398 | 1 |

On both walks the longest step occurred on a tick without a cell
change. On the plain the longest change took 16.489 ms for two
departures at tick 15,947. After the teleport, ticks 15,552, 15,597
and 15,608 took 6.408, 6.041 and 0.701 ms. In town the three longest
changes each applied one arrival. They took 13.088, 12.602 and
11.203 ms at ticks 14,174, 16,214 and 24,078. The first two fell
during entry into a house. None waited on a worker. This points to
work in the step itself. The timers do not separate its systems.

### What the plain costs a player

**The 19.853 ms at p95 was processor time through submission alone.**
It exceeded a 60 Hz display interval even before the renderer waited
for the GPU. All 134 of 906 samples above 16.6 ms exceeded that limit
on the processor. The GPU peaked at 14.620 ms. In those 134 pictures
recording commands and submitting them took 84% of the total processor
time. The median was 15.710 ms there and 3.106 ms in composition.
Fifty of the 134 pictures uploaded no cell data.

At full speed those same 134 poses took 7.286 ms at the median to record.
At every sampled tick across both rates, the upload counts, stream
residency, draw counts and direct triangle counts matched. A lower
processor clock between widely spaced pictures could contribute to
the difference. We did not measure clock rates.

A window that took this long to submit a picture would miss its
16.67 ms budget for that picture even with the CPU and GPU working
in parallel. A window draws more often, can spread uploads over many
pictures and can reuse work between them. The sample counts cannot
tell how often a player would see a late frame.

### The large upload in town

At tick 7,300 both runs uploaded 251.66 MiB, almost all geometry pages
from `2_-1` and `2_0`. At 60 Hz the processor spent 9.279 ms composing
and 74.506 ms recording and submitting. GPU work took 11.460 ms.
The exact picture took 112.459 ms through the wait. At full speed
submission took 63.836 ms and the whole picture took 99.391 ms.

Only an exact picture or a view being loaded takes all those pages at
once with the default settings. In an [open window](../../crates/game/src/picture.rs)
the [queue](../../crates/render/src/renderer/world/residency.rs) shares
2 MiB per picture across views. The
[page writer](../../crates/render/src/renderer/world/pages.rs) can split
even one page across pictures. The window keeps the last
complete or distant version until the replacement is ready. Uploading
this much would take at least 126 pictures if the same pages remained
in demand. The 83.786 ms submission measures the exact path. The byte
limit alone cannot guarantee a bound on time in a window.

## Navigation storage on one square kilometre

The [navigation memory tests](../../crates/nav/src/mesh/tile/memory.rs)
count retained buffers at their allocated capacity. Most of the original
cost came from keeping the floor samples of every tile. The mesh now
stores the region once per continuous run and encodes the exact changes
in height. Installed cells share geometry with the worker result. Only
the connections at changed edges need their own buffers.

The routine tests use 128 × 128 m of rolling ground. Scaling their counts
by area gave 120.10 MB/km² for a single mesh and 128.63 MB/km² for four
worker batches. We also ran the same count on a whole square kilometre
without scaling. Terrain samples were 1 m apart. The navigation grid
used its default 20 cm spacing. A post every 8 m along both axes gave
15,625 posts in the square.

| Layout | Tiles | Polygons | Heights, MB | All tile data, MB | Total, MB |
| --- | ---: | ---: | ---: | ---: | ---: |
| One field | 6,241 | 50,171 | 68.65 | 105.64 | 117.52 |
| 16 cells | 6,084 | 50,014 | 68.35 | 105.20 | 126.47 |

For the large case we used the test's `patch(0, 0, 1000)` and a 4 × 4
map of 250 m cells, each with 10 m of extra input on all sides.
The map rounds cell boundaries to the nearest navigation tile edge.
The single mesh includes every tile touching the field. This accounts
for the different tile counts.

The single mesh held 26,404,036 floor samples. The previous layout
needed a 32-bit offset for each column plus an end offset per tile
(108.77 MB), then a 16-bit region and 32-bit height for each sample
(158.42 MB). That gives **267.19 MB for heights alone** on these same
inputs. The new representation uses 68.65 MB, saving 74.3%. Applying the
same calculation to the 16 cells gives 263.97 MB before and 68.35 MB
after. These comparisons use the sizes of the old arrays for the current
samples. They do not compare process memory across releases.

Both totals are below 150 MB. Heights are part of the tiles. Totals
include the index, source geometry and allowances for names, tree
entries, the retained worker inputs and the connections that changed
on joining. These counts estimate navigation storage alone. They exclude
temporary allocations, the physics world, graphics and allocator overhead.

## Repeated crossings and a save with changes

We repeated the longest sprint on the plain at full speed, reversing
direction at each end. Crossings 10 and 20 finish in the same place
and direction. The run covered 396,000 ticks and 6,601 pictures.
As in the other full-speed run, the simulation outran the workers.
It waited on 1,402 ticks.

Process memory comes from the OS. It can include other live resources
and can overlap GPU memory on this machine. One MB is one million bytes.

| Crossing | Tick | Process MB | Streamed MB | Of which idle MB | Mesh MB |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 19,800 | 1,099.514 | 182.219 | 112.896 | 49.085 |
| 6 | 118,800 | 1,725.235 | 746.853 | 677.619 | 121.579 |
| 7 | 138,600 | 1,800.077 | 792.311 | 722.987 | 127.682 |
| 10 | 198,000 | 1,802.338 | 793.320 | 724.086 | 127.028 |
| 15 | 297,000 | 1,804.157 | 751.412 | 682.089 | 121.937 |
| 20 | 396,000 | 1,805.222 | 775.779 | 706.545 | 125.176 |

The cache filled over the first seven crossings. Stream residency
peaked at 767.92 MiB, just below the 768 MiB limit. The stream and
mesh counts overlap. At crossings 10
and 20 the active part of the stream was the same 69.234 MB. The
rest was idle data available for reuse or eviction. Process memory
grew by 2.884 MB, or **0.16%**, between those crossings. That meets
the 3% target over this interval. It does not rule out slower growth
over a longer run.

In a separate walk on the plain, we changed the colors of 1,000 distinct
entities as their cells arrived. We checked those colors on each later
arrival. At the end we saved, took another step, restored and compared
both the hash and the tick.

The complete save was **416,886 bytes**. All 1,000 edited entities
left the live set and returned with the correct colors. The restored
tick and hash matched.

## From editing a cell to seeing its new color

Each measurement starts before writing the file and ends when the center
pixel of a new picture shows the changed color. A box in the first
cell alternates red and green. Both modes watch files. The polling
interval elapses before the edit, outside the timer. Both runs use the
default levels of the two models in town. We edited the same file five
times per run and reversed the order of runs for the second set. The
table gives ten edits per mode. Times are milliseconds.

| Walk | Loaded | Median | Min | Max | Most pictures to see the edit |
| --- | --- | ---: | ---: | ---: | ---: |
| Plain | All cells | 4,889.754 | 4,856.226 | 5,075.197 | 1 |
| Plain | Map | 95.316 | 93.193 | 134.265 | 1 |
| Town | All cells | 145.754 | 133.521 | 180.229 | 1 |
| Town | Map | 87.069 | 78.503 | 100.666 | 1 |

All 40 writes showed the requested color in the very next picture.
The slowest map edit was faster than the fastest edit with all cells
loaded on each route. The largest saving on the plain came before
drawing. The median step after the write fell from 4,443.7 ms to
73.6 ms. In town it fell from 126.2 to 70.1 ms. These are visible
material edits with the watcher ready to poll. They do not measure
edits that need to compile a shader.

## A scene without a map

We compared the small `pace` scene with the program kept at revision
`a7439592`. The state after 100 measured ticks and all eight picture
hashes matched across five starts of each program. The
[`--count` comparison](../../crates/game/src/work.rs) checks image
hashes at 960 × 540 and times drawing at 1920 × 1080. Both versions
used 20 passes, 59 pipelines, 170,941 triangles and 76 draws in the
separate timing run.

The [timing run](../../crates/game/examples/pace/main.rs) starts
the clock just before launching a process. The first response includes
connecting to it and asking for the state hash. The first picture
includes saving a 1280 × 720 PNG. The regular picture timings use
1920 × 1080.

Times below are medians in milliseconds. `pace` alternates the two
programs over nine rounds. It compares the 10th percentiles in each
round, then takes the median of the paired ratios. The change column
therefore need not equal the ratio of the overall medians.

| Measure | Earlier | With the changes | Paired change | Noise |
| --- | ---: | ---: | ---: | ---: |
| First response | 5.867 | 5.917 | +2.4% | 1.4% |
| First picture | 342.8 | 406.1 | +0.4% | 0.8% |
| Tick between pictures | 0.097 | 0.098 | +0.8% | 1.0% |
| Picture on the CPU | 0.529 | 0.525 | +0.4% | 1.2% |
| Picture on the GPU | 2.896 | 2.908 | +0.0% | 0.4% |

The steady timings were within the reported noise. First picture
times varied widely. The 10th percentiles were 98.6 and 98.1 ms. The first
response exceeded the noise estimate. The tool reported no slowdown
above its 5% threshold. That leaves the smaller startup difference
unsettled.

## Reproduce

Use a release build on a quiet machine. The
[example](../../crates/game/examples/world_walk/main.rs) writes one
JSON record per line. Run the first two walks again with `--paced`
for the 60 Hz results. Use separate processes for the other comparisons.

- For pictures, add `--pictures FOLDER` to each walk. Repeat with another
  folder, replacing `--rooms` with `--no-rooms --no-depth`.
- For hashes, add `--hashes FILE` to each walk, once each with
  `RAYON_NUM_THREADS` set to 1, 18 and 2. Add `--delay` in the last case.
  Compare the three files for each route.

```sh
cargo build --release -p agentengine-game --example world_walk --example pace
walk=target/release/examples/world_walk
"$walk" plain --map --rooms
"$walk" town --map --rooms --hall pieces --scan pieces
"$walk" plain --map --rooms --crossings 20
"$walk" plain --map --rooms --edits 1000
"$walk" plain --reload 5
"$walk" plain --map --rooms --reload 5
"$walk" town --map --rooms --reload 5
"$walk" town --reload 5
target/release/examples/pace --count --against ORIGINAL
target/release/examples/pace --against ORIGINAL
```

`ORIGINAL` is the file written by `pace --write ORIGINAL` at the
start of the comparison (revision `a7439592`). Keep its companion
program beside it for both comparisons. Repeat the four `--reload`
commands in reverse order to collect the second set of edits.
