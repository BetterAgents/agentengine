# Walking two worlds loaded in full

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · macOS 27.2.1 · Metal ·
1920 × 1080 · Rust 1.100.1 release · engine revision `a7439592` with the timing example

How much work reaches one picture when all cells and interiors stay in memory?
On the **4 × 4 km plain** the GPU took 18.71 ms at the 95th percentile. Choosing
which copies of trees to draw was the largest GPU interval. The first simulation
step took 9.67 s, and a save took 650 MB. The **town** reached 18.89 ms on the
GPU at the same percentile. Even from inside a house, the engine sent millions
of triangles to the camera and both shadow maps.

The plain has 256 forested terrain tiles and 40 houses. The town has streets, 60 furnished
houses, a hall of 5,000,000 triangles and a single uneven surface of 1,048,576
triangles with both flat and detailed regions. Neither scene requests image files.
These walks give no evidence for prioritizing small texture levels.

## Loading, memory and sample sizes

| Measure | Plain | Town |
|---|---:|---:|
| Entities at start | 8,875 | 12,566 |
| Read, parse, instantiate (ms) | 27.3 | 24.5 |
| First step (ms) | 9,665.2 | 28.0 |
| First picture, including opening the card (ms) | 1,069.1 | 7,975.3 |
| Resident after first step (MB) | 7,303.4 | 207.4 |
| Resident after second picture (MB) | 7,680.5 | 4,027.8 |
| Largest resident sample at a leg end (MB) | 7,690.9 | 4,036.5 |
| Resident at the end (MB) | 7,683.3 | 531.6 |
| Complete save (bytes) | 650,016,287 | 7,979,933 |
| Route ticks | 50,701 | 24,881 |
| Timed pictures | 906 | 475 |
| Pictures with GPU timestamps | 906 | 475 |
| Extra captures | 16 | 18 |

Peak resident memory over the whole process, including construction, image readback and
saving, was 12,481 MB on the plain and 4,297 MB in town (`/usr/bin/time -l`).
Town residency dropped in two large steps. A process sample alone cannot distinguish
pages reclaimed by the OS from objects freed by the engine. The mesh counter stayed
constant in both runs.

## One step or picture

Times in milliseconds, **median / 95th percentile / 99th percentile / maximum**.
The step and the picture are timed separately. Submission includes both composing
the scene and recording commands.

| Work | Plain | Town |
|---|---:|---:|
| Step | 1.856 / 2.168 / 2.210 / 8.662 | 0.511 / 0.840 / 0.876 / 13.947 |
| Compose | 3.643 / 3.676 / 3.701 / 3.749 | 0.898 / 0.927 / 0.938 / 1.030 |
| Record | 3.473 / 3.874 / 4.047 / 4.349 | 0.305 / 0.399 / 0.450 / 0.501 |
| Through submission | 7.120 / 7.529 / 7.723 / 8.059 | 1.203 / 1.312 / 1.383 / 1.433 |
| Wait and resolve | 18.583 / 20.007 / 20.254 / 34.658 | 9.172 / 20.373 / 24.119 / 26.248 |
| Picture through wait | 25.660 / 27.450 / 27.762 / 41.756 | 10.385 / 21.614 / 25.454 / 27.423 |
| GPU span | 17.328 / 18.711 / 18.957 / 33.384 | 7.907 / 18.890 / 22.888 / 25.454 |

The highest synchronous picture times were at tick 24,960 on the plain and tick
4,200 in town. The walk to and from the uneven surface (ticks 10,401–11,000,
12 pictures) took 11.18 ms on the GPU at the median and 16.35 ms at the 95th
percentile. The hall (ticks 21,317–23,236, 34 pictures) took 11.56 and 16.28 ms.
The costliest town picture came well before reaching either model.

## Geometry and visibility

Min / median / max over extra captures. The triangle totals include the actual
indirect counts, read back after completion. Draw calls count the engine's camera
and shadow batches. One batch can issue several indirect commands.

| Measure | Plain | Town |
|---|---:|---:|
| Camera triangles | 6,687,653 / 10,938,166 / 13,498,639 | 2,645,081 / 8,984,425 / 14,030,376 |
| Shadow triangles | 8,383,500 / 12,884,810 / 13,365,693 | 10,000,288 / 17,968,848 / 23,049,359 |
| Draw calls | 204 / 631 / 1,097 | 7 / 52 / 58 |
| Mesh bytes | 83,516,888 / 83,516,888 / 83,516,888 | 271,951,408 / 271,951,408 / 271,951,408 |

At town tick 420 inside a house, the camera received 8,984,425 triangles and the
shadows 17,968,848. Of 442 items covering at least one sample, 423 were completely
hidden. At tick 22,740 facing out of the hall, the corresponding counts were
5,000,145 and 10,000,288 triangles, with neither of the two sampled items completely
hidden. Dropping whole hidden objects alone cannot reduce that second workload.

| Coverage across the extra captures | Plain | Town |
|---|---:|---:|
| Fully hidden items | 2,217 of 2,496 (88.8%) | 17,945 of 18,392 (97.6%) |
| Hidden item samples | 592,482 of 1,300,840 (45.5%) | 1,187,686 of 2,090,413 (56.8%) |

Each item contributes once at each 320 × 180 sample its projected surfaces cover
inside the camera range. An item is fully hidden if it wins no sample. Samples
hidden by another item measure overlap. A small object can fall between sample
centres, distant scatter is absent from the inspection geometry, and the coarse
surfaces can differ from those drawn. This estimate excludes self-occlusion and
shadow maps. It cannot give the fraction of GPU time recoverable by culling.

## Passes

Mean milliseconds per picture. The CPU column measures from the start of encoding a pass
to the next pass or submission, including setup in between. It uses the extra captures
only. It excludes preparation before the first pass and the submission itself.
The GPU column uses the whole timed route. Overlapping intervals contribute only
the part after earlier passes, so a zero need not mean a free pass. The rows sum
repeated labels within one picture. A dash means the pass was absent.

| Pass | Plain CPU | Plain GPU | Town CPU | Town GPU |
|---|---:|---:|---:|---:|
| assembly visibility | 0.6912 | 7.9138 | – | – |
| blur | 0.0039 | 0.0685 | 0.0024 | 0.1252 |
| canvas | 0.0008 | 0.0309 | 0.0007 | 0.0528 |
| copy depth | 0.0003 | 0.0602 | 0.0006 | 0.1219 |
| half | 0.0005 | 0.6581 | 0.0004 | 1.1142 |
| lens | 0.0044 | 0.0285 | 0.0015 | 0.0526 |
| lens light | 0.0004 | 0.0152 | 0.0003 | 0.0273 |
| node motion | 0.0030 | 0.0260 | 0.0013 | 0.0117 |
| reflection | 0.0015 | 0.0000 | 0.0006 | 0.0003 |
| shadow | 0.0088 | 2.5674 | 0.0032 | 3.0193 |
| sky cube | 0.0008 | 0.0000 | 0.0006 | 0.0000 |
| solid | 0.0166 | 4.3468 | 0.0012 | 4.0403 |
| transparent | 0.0009 | 0.3819 | 0.0005 | 0.7240 |
| GPU gaps | – | 0.1520 | – | 0.0246 |

The count of pipelines stayed at 38 on the plain and 30 in town.
For a separate small scene, `pace --write` at the same resolution gave median tick,
processor picture and GPU picture times of 0.100, 0.522 and 2.965 ms. It counted
170,941 triangles, 76 draws, 20 passes and 59 pipelines.

## How to repeat it

Use the release build with the pinned Rust toolchain. Run each command on a quiet machine,
redirecting standard output to keep the individual steps, pictures and counts.

```sh
cargo build --release -p agentengine-game --example world_walk
target/release/examples/world_walk town --pictures target/walks \
  --detail 60,240,420,840,1080,5760,10320,10560,10680,11001,11400,16680,21360,21720,22260,22740,23760,24780
target/release/examples/world_walk plain --pictures target/walks \
  --detail 480,1020,1260,1500,1980,13800,15551,15840,16200,26400,30240,31320,37440,40500,46080,50640
```

The [example](../../crates/game/examples/world_walk/main.rs) writes the
[generated scenes](../../crates/scene/examples/worlds/fixture/mod.rs) to a new temporary
folder on every run. Seed 7 fixes the files and poses. Both runs load every scene at once,
including all interiors. File generation is outside loading time. The OS can cache what was
just written. Navigation and physics build on the first tick. The first picture opens the
card, prepares the scene and shaders and draws at the starting point.

The camera walks at 2 m/s, runs at 12 m/s, enters and exits 20 houses, teleports in one
tick and comes back. Each step sets the exact pose from the route, then updates navigation
and physics. The camera follows the script independently of collisions. File watching and
automatic crash recording are off. The game keeps the previous poses as in a window.
The first 46 ticks and two starting pictures are separate from the distributions.

The clock covers every game step. At route tick 1, every 60th tick and each leg end,
the game draws the current pose at full resolution and waits for its GPU timestamps.
Coincident ticks count once. Use `--every 1` to draw every tick. The figures describe
sampled pictures, so the maximum can miss spikes between samples. Percentiles use
the value at rank ⌈p × count⌉. The wait includes timestamp readback. A window can overlap
work on the CPU and GPU. A synchronous picture through the wait measures latency.

Each selected detail tick gets another draw, timed separately. It reads back the indirect
counts and estimates coverage with the same coarse mesh projections as `inspect`. Use
`--pictures FOLDER` to save these views as PNGs. File writing and sampling the process
resident set with `ps` happen outside the timers. Memory uses decimal MB. The mesh
counter can overlap resident memory on a unified memory machine. The save holds the
entire game including the player data and tick.
