# Lighting, physics and animation on the Mac mini

**26 December 2026** · Apple M5 Pro (18 CPU cores, 20 GPU cores), 64 GB, macOS 27.2.1, Rust 1.100.1.
Release builds used optimization level 3, thin LTO and eight codegen units. Other jobs shared the machine.

The original measurements below compare `0ea20a31a221` with the optimizations developed against it.
Three commits then landed on `main`, including a change to run animation on the caller for fewer than
16 figures. A separate comparison against `02a3f6aaf540` measures what the integrated changes add.
The two comparisons overlap and their speedups cannot be combined.

## Integration check against `02a3f6aaf540`

These measurements isolate this change on top of `02a3f6aaf540`, before the independent navigation
change in `bbbfa7b1262e`. That baseline already runs small batches on the calling thread.
The integrated code evaluates exact poses directly and runs batches of up to 256 figures on the calling thread.

### Whole scene at 1080p

The times are medians in milliseconds unless marked otherwise. The paired change in time and noise come
from the fastest tenth of each round in [`pace`](../../crates/game/examples/pace/main.rs). A negative change
means less time. The benchmark separately measures a warm launch through the first 1280 × 720 PNG.

| Work | Before | After | Paired time change | Noise |
|---|---:|---:|---:|---:|
| start to first answer | 6.447 | 6.427 | +0.3% | 2.7% |
| start to first picture | 102.1 | 99.2 | +0.7% | 5.1% |
| a tick between two pictures | 0.167 | 0.168 | -3.8% | 11.3% |
| ticks per second, no pictures | 10420 | 10780 | -5.2% | 2.2% |
| a picture, on the processor | 0.898 | 0.917 | +2.0% | 4.5% |
| a picture, on the graphics card | 6.900 | 6.960 | -0.2% | 6.5% |

The run passed the 5% regression check. CPU and GPU time per picture were both within the estimated
noise. The earlier 17–31% CPU reductions below include work that had already landed by this comparison.
This run gives no evidence of a comparable additional improvement in overall frame time.

After incorporating `bbbfa7b1262e`, the combined build also passed against the saved `02a3f6aaf540` baseline.
CPU medians were 1.559 → 1.547 ms per picture and GPU medians were 6.971 → 6.851 ms. The paired changes
of −1.2% and −0.4% were within the estimated noise of 2.7% and 19.1%, respectively.

### Focused comparisons

Medians of five alternating pairs in µs per call, using the same workloads as the original comparison below.
Values above 1× mean the work took less time. The synchronized worlds contain fixed bodies.

| Work | Before, µs | After, µs | Before ÷ after |
|---|---:|---:|---:|
| First probe, slot zero of 50,000 | 0.0037 | 0.0029 | 1.27× |
| First probe, last of 50,000 | 12.2468 | 0.1984 | 61.73× |
| Read 50,000 dense transforms | 44.7942 | 45.1536 | 0.99× |
| 128 lamps, first probe, 50,000 slots | 5.6406 | 5.3135 | 1.06× |
| 128 lamps, last probe, 50,000 slots | 1,599.4580 | 17.3528 | 92.17× |
| 3D sync, 100 spread over 50,000 | 157.4688 | 30.6797 | 5.13× |
| 2D sync, 100 spread over 50,000 | 151.3855 | 30.8841 | 4.90× |
| 3D step, 100 spread over 50,000 | 284.0835 | 162.0312 | 1.75× |
| 3D sync, 5,000 of 5,000 | 283.2920 | 64.8958 | 4.37× |
| 2D sync, 5,000 of 5,000 | 258.2710 | 44.4792 | 5.81× |
| 3D step, 5,000 of 5,000 | 347.9375 | 132.8438 | 2.62× |
| Exact pose, 1 figure | 0.6644 | 0.5422 | 1.23× |
| Exact pose, 4 figures | 2.5420 | 2.1071 | 1.21× |
| Exact pose, 16 figures | 152.4272 | 8.3223 | 18.32× |
| Exact pose, 64 figures | 240.7295 | 32.8307 | 7.33× |
| Exact pose, 128 figures | 328.5210 | 65.7240 | 5.00× |
| Exact pose, 1,000 figures | 772.4170 | 343.0000 | 2.25× |
| Interpolate 4 figures at 0.5 | 1.8101 | 1.8006 | 1.01× |
| Keep poses of 4 figures | 0.9524 | 0.9320 | 1.02× |

At 50,000 slots, avoiding repeated searches saved about 1.58 ms when the probe was last and less than
1 µs when it was first. The baseline switched to workers at 16 figures, which explains the jump between
4 and 16. Dispatch cost varies with other work on the machine.

The three `pace` scenes matched at ticks 0, 60 and 180 in both simulation hash and PNG checksum.
Replaying the same step counts matched all 60 pairs of 2D and 3D physics hashes in the ten focused runs.
On top of `bbbfa7b1262e`, 2,404 workspace tests passed with 16 ignored. The separate pre-merge test
also built and ran a game from each of the 12 starting templates.

## Original comparison against `0ea20a31a221`

- At 1080p, the benchmark estimated 17.1% and 30.9% less CPU time per picture in two comparisons. The GPU still
  took longer than the CPU on the updated build. Shared load makes an FPS prediction unreliable.
- The largest repeatable saving was avoiding one long probe search per light. With the first probe at the end of
  50,000 slots, synchronizing 128 lamps went from 3.086 ms to 0.022 ms. When the probe occupied slot zero, both
  took about 8 µs.
- With 100 bodies spread over 50,000 slots, the median complete 3D step fell from 441 to 212 µs. Four exact
  poses fell from 24.61 to 2.97 µs. Large crowds varied more.
- Keep physics threads optional. With 5,000 active boxes they saved 4.45 ms per step, but they cost 0.40 ms with
  1,000 active boxes. Half-resolution particles can save time at the cost of different pixels.

### Original 1080p results

The original executable and numbers were saved with `pace --write` before editing. The first comparison of the
final builds used `pace --against` to launch the two executables in alternating order. Each group of nine rounds
alternated which build went first, with 36 measured launches per build and 810 pictures in play at 1920 × 1080.
Startup includes a 1280 × 720 PNG, after warming the system caches. Times are in milliseconds except for ticks
per second. The last two columns are the benchmark's own time estimates from the fastest tenth of each round. A
negative time change means faster, even for the row showing ticks per second. Those percentages can differ from
the change in overall medians.

| Work | Before, median | After, median | Time change | Noise |
|---|---:|---:|---:|---:|
| start to first answer | 9.355 | 9.026 | -1.3% | 4.2% |
| start to first picture | 199.3 | 195.4 | +3.6% | 16.2% |
| a tick between two pictures | 0.268 | 0.258 | -3.1% | 2.5% |
| ticks per second, no pictures | 7822 | 7978 | -7.0% | 4.5% |
| a picture, on the processor | 2.653 | 1.545 | -17.1% | 8.2% |
| a picture, on the graphics card | 6.729 | 6.171 | -12.9% | 9.8% |

Both original runs passed the benchmark's 5% regression check. The paired CPU estimates were −17.1% and −30.9%,
with 8.2% and 17.9% noise. During the second run more builds began. Its CPU medians were 7.458 → 1.503 ms, GPU
medians 6.815 → 5.850 ms and first pictures 240.2 → 236.0 ms. The large swing in baseline CPU time makes the
median ratios unreliable as a general prediction. No GPU code changed and no clear startup improvement was
established.

The original standalone run recorded 215.5 ms to first picture. Each paired comparison reran that executable
alongside the updated build. The picture used 20 passes and 59 pipelines for 114,705 triangles in 76 draws. CPU
and GPU times overlap. The focused speedups below cannot be combined into an FPS prediction.

### CPU workloads

Times in **microseconds** per call. Each cell is the median of ten process medians in two sets of five pairs.
Each process measured 21 batches after warm-up and calibration. The two executables alternated starting order,
with the order reversed for the second set. A temporary harness inside the game crate called `Stage::sync`,
`figures::shown`, `World::first`, `Physics::sync` and `Physics::step` directly. It warmed up with five calls,
then doubled the batch size until it took at least 500 µs or reached 131,072 calls. It times steady-state work
with initialization outside the measured region.

| Work | Before, µs | After, µs | Before ÷ after |
|---|---:|---:|---:|
| First probe, slot 0 of 50,000 | 0.0040 | 0.0046 | 0.88× |
| First probe, last of 10,000 | 4.3586 | 0.0756 | 57.69× |
| First probe, last of 50,000 | 23.0111 | 0.2196 | 104.77× |
| Read 50,000 dense transforms | 66.9323 | 58.8255 | 1.14× |
| 128 lamps, no probe column, 50,000 slots | 6.0194 | 5.6486 | 1.07× |
| 128 lamps, first probe, 50,000 slots | 8.1273 | 7.8971 | 1.03× |
| 128 lamps, last probe, 10,000 slots | 498.6250 | 11.3542 | 43.92× |
| 128 lamps, last probe, 50,000 slots | 3,086.4790 | 21.7200 | 142.10× |
| 128 lamps after removing last probe, 50,000 slots | 3,041.9585 | 5.9775 | 508.90× |
| 3D sync, first 100 of 50,000 | 143.4584 | 2.9071 | 49.35× |
| 3D sync, 100 spread over 50,000 | 252.4270 | 38.3815 | 6.58× |
| 2D sync, 100 spread over 50,000 | 237.9584 | 38.0820 | 6.25× |
| 3D step, 100 spread over 50,000 | 441.1667 | 212.3175 | 2.08× |
| 3D sync, 5,000 of 5,000 | 418.7812 | 98.5702 | 4.25× |
| 2D sync, 5,000 of 5,000 | 377.4065 | 67.9219 | 5.56× |
| 3D step, 5,000 of 5,000 | 551.7082 | 212.3230 | 2.60× |
| Exact picture, 1 figure | 1.0048 | 0.7437 | 1.35× |
| Exact picture, 4 figures | 24.6068 | 2.9744 | 8.27× |
| Exact picture, 16 figures | 103.6767 | 11.9450 | 8.68× |
| Exact picture, 32 figures | 254.0156 | 23.7135 | 10.71× |
| Exact picture, 64 figures | 734.3645 | 48.6185 | 15.10× |
| Exact picture, 128 figures | 609.7812 | 94.9661 | 6.42× |
| Exact picture, 1,000 figures | 2,825.8755 | 1,723.7710 | 1.64× |
| Interpolate 4 figures, weight 0.5 | 23.4738 | 2.5482 | 9.21× |
| Keep poses of 4 figures | 49.8765 | 1.3267 | 37.59× |

- The lights occupy the first 128 slots and the stage synchronizes the entire scene. The late-probe and
  removed-probe cases previously repeated a long scan for each lamp. An absent column or a probe near the start
  was cheap already. Dense iteration is unchanged.
- The sync cases have transforms on every slot and fixed bodies with ball colliders on the selected slots. A
  full 3D step includes the remaining passes over the physics link table. A high last occupied slot still costs
  more than a compact group. Changed collider columns and replacement models still run shape checks.
- The figures use the built-in mannequin running or walking. The exact path evaluates each graph and rig in a
  single pass. Groups of up to 256 run on the calling thread. Larger groups use the ordered job pool. Bone
  count, graphs, and other work can shift the crossover.

### Sensitivity to CPU load

The table above combines both sets. Here are their separate medians in µs. The second set coincided with a
further rise in machine load. The 1,000-figure result changed direction between runs, so there was no reliable
gain there. The lighting and sparse physics results were more consistent.

| Work | First before | First after | Second before | Second after |
|---|---:|---:|---:|---:|
| First probe, last of 50,000 | 23.335 | 0.220 | 22.560 | 0.220 |
| 128 lamps, last probe, 50,000 slots | 3,185.542 | 21.719 | 2,943.875 | 21.980 |
| 3D sync, 100 spread over 50,000 | 242.458 | 38.706 | 256.396 | 38.190 |
| 3D step, 100 spread over 50,000 | 450.666 | 232.552 | 436.771 | 211.177 |
| Exact picture, 4 figures | 20.417 | 2.952 | 27.625 | 3.066 |
| Exact picture, 64 figures | 887.010 | 48.307 | 720.750 | 48.930 |
| Exact picture, 128 figures | 608.688 | 96.026 | 610.875 | 93.906 |
| Exact picture, 1,000 figures | 5,290.000 | 1,217.042 | 1,316.625 | 2,670.375 |

### Why 256 figures

The first version sent batches of 64 and above to the pool. The 64- and 128-figure results were sensitive to
scheduling. For example, the 64-figure median was 181 µs with a range from 53 to 365 µs across the five runs. A
separate experiment compared serial and parallel execution of the same pose and rig work with the normal pool
and with four workers. Each cell shows the median of three runs, each containing 21 alternating batches, in µs.
Library preparation and scene lookup are excluded.

| Figures | Serial | Default pool | Serial in four-worker run | Four workers |
|---:|---:|---:|---:|---:|
| 4 | 2.82 | 10.87 | 2.81 | 12.11 |
| 64 | 46.46 | 139.40 | 45.79 | 56.03 |
| 128 | 91.69 | 299.35 | 93.19 | 106.38 |
| 256 | 186.73 | 472.21 | 187.50 | 197.10 |
| 1,000 | 750.04 | 1,044.06 | 758.42 | 805.73 |

Both pools were slower under this load. In a lighter run, 1,000 figures took 748 µs serial and 683 µs with
workers. The engine keeps parallelism for larger crowds, where more expensive graphs can also benefit. The
engine leaves the size of the pool unchanged.

As a sensitivity check, five pairs with one Rayon worker took 78.43 → 2.84 µs for four figures and 1.845 → 2.813
ms for 1,000 figures. One worker still involves a handoff to another thread. It differs from executing on the
caller. These numbers are separate from the main measurements and reinforce the uncertainty for crowds under
contention.

### Physics in motion

The original serial executable and updated serial and threaded executables each went first once in three
rotating rounds. Small differences in active scenes warranted four more pairs using only the serial builds,
alternating order. The serial comparisons below use all seven rounds. A run of `physics_times` warms up the
active boxes and characters for 60 steps, then reports the median of 120 steps. The sleeping pile settles first
and the forced-awake pile runs 5 warm-up and 60 measured steps. Times are medians of run medians in milliseconds
per step.

| Work | Original, ms | Updated, ms | Original ÷ updated |
|---|---:|---:|---:|
| 1000 active boxes | 1.8800 | 1.8400 | 1.02× |
| 5000 active boxes | 13.6000 | 13.2700 | 1.02× |
| 5000 boxes in a pile, at rest after 360 steps | 0.5200 | 0.2300 | 2.26× |
| the same pile when nothing may sleep | 13.4400 | 13.3900 | 1.00× |
| 100 characters among 300 boxes on a floor | 1.5800 | 1.5300 | 1.03× |
| 100 characters among 300 boxes on hills | 4.4600 | 4.4700 | 1.00× |

The sleeping pile took 56% less time with the new column check. The changes to active workloads were small
relative to the run-to-run variation. For example, the 1,000-box results ranged from 1.51 to 2.01 ms on the
original build and 1.11 to 2.06 ms on the updated one.

### Optional threading

These results include both three pairs and the three rotating rounds above for a total of six measurements per
mode on the updated engine. The benefit depends on the number of active contacts and available workers. The box
simulation benefited most with thousands of bodies awake. Running the character scene on a floor took longer
with threads.

| Work | Default, ms | Threads, ms | Default ÷ threads |
|---|---:|---:|---:|
| 1000 active boxes | 1.8400 | 2.2400 | 0.82× |
| 5000 active boxes | 13.1800 | 8.7350 | 1.51× |
| 5000 boxes in a pile, at rest after 360 steps | 0.2300 | 0.2300 | 1.00× |
| the same pile when nothing may sleep | 13.2500 | 9.1750 | 1.44× |
| 100 characters among 300 boxes on a floor | 1.5500 | 2.3250 | 0.67× |
| 100 characters among 300 boxes on hills | 4.6100 | 5.7450 | 0.80× |

Both builds produced the same 180-step physics hashes in the two active box and two character scenarios. In
table order the hashes were `f7447c543fdb6e6b`, `15326eeffb1096a7`, `8610e3452d105ada`, `4188dd2f702ca24a`. Both
box hashes also agree with the original release executable. The `agentengine-game` feature `physics-threads`
forwards `agentengine-physics/threads` only to dimensions already selected. Add it alongside `physics` or
`physics-flat` when the workload benefits. The default stays serial.

### Particles and Metal

The existing `fight` example compared full and half resolution at 1920 × 1080. Each run takes the shortest time
per picture across four rounds. The median of five runs was 9.59 → 5.65 ms at 4 samples and 5.71 → 5.19 ms at 1
sample. Each round contains 60 pictures. Absolute RGBA differences averaged 0.129 on a 0–255 scale. The maximum
was 52 at 4 samples and 32 at 1 sample. `Settings::quick_effects` stays off by default, and the 3D template
already switches it on. The host passes the setting to the particle renderer for headless and windowed drawing.

The Mac uses Metal. The host already warms graphics asynchronously and the renderer bundles compatible embedded
shader stages, sharing identical entries. The bundle code deliberately excludes compute stages and shaders read
back from files. Broadening that path would require new checks for buffer access. The repository documents that
wgpu exposes no application pipeline cache here. DXC is specific to Direct3D 12. No shader, compiler, or
pipeline policy changed. Startup data measures repeated process launches with warm caches, so it cannot
establish a cold-install compiler improvement.

### Correctness

- The original workspace run passed 2,387 tests with 16 ignored. Both 2D and 3D builds with threaded physics
  passed.
- State hashes and PNG checksums matched for all three `pace` scenes at ticks 0, 60 and 180.
- Calibration changes the number of steps taken by a faster build. Replaying the exact counts in 21 logs matched
  all 126 pairs of 2D and 3D physics hashes. Of these, 66 replayed original results on the updated engine and 60
  checked repeatability on that engine.

## Repeating the standard benchmarks

Run these commands from the repository root. Keep the baseline file and the executable saved beside it
when switching revisions. The focused timings above used the temporary harness described under CPU workloads.
The [physics example](../../crates/physics/examples/physics_times.rs) also measures syncing 100 colliders
across 100, 10,000 and 50,000 entities.

```sh
turn() { cargo run -q -p agentengine-cli -- turn --long -- "$@"; }

# On the baseline revision
turn cargo run --release -p agentengine-game --example pace -- --write target/pace.txt

# On the revision under test
turn cargo run --release -p agentengine-game --example pace -- --against target/pace.txt
turn cargo run --release -p agentengine-physics --example physics_times
turn cargo run --release -p agentengine-physics --example physics_times --features threads
turn cargo run --release -p agentengine-particles --example fight
```
