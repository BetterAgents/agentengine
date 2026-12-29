# Timing a picture on a streamed walk

28 December 2026 · Apple M5 Pro · 18 cores · 64 GB · macOS 27.2.1 · Metal · Rust 1.100.1 release

The [earlier walk](2026-12-28-streamed-walks.md) advanced the simulation
60 times per second and usually drew once a second. The processor can
slow down between those pictures. To measure continuous work, draw every
tick. To see how often the application actually hands off a picture,
play the same commands in a window.

## Window size and repeatability

An initial run requested a 1920 × 1080 point window on a desktop with
less usable space. On the plain, macOS supplied 1920 × 933 pixels on the
first run and 1920 × 935 on the second. The comparison rejected the
different frame sizes. On each route both exact runs and both windows
gave the same final state hash after 2,450 ticks. We excluded all timings
from that trial because other processes used more than half a processor
on average.

The example now requests **1280 × 720 points** for a window. The
`--window-size WIDTHxHEIGHT` option changes that request for a larger or
smaller desktop. `walk.window_points` records the request. The frame log
and `displays` give the physical sizes supplied by the system. They can
differ from the request on a high-density display. Exact pictures still
use `walk.size` in pixels at **1920 × 1080**.

## How to repeat the walks

The new examples used the changes in this report on top of
`4ea0dc30`. The release profile keeps line tables. We saved both
original examples at `f16b6402` before adding timers. The builds also
differ in the code between those revisions and in support for windows.

| Release executable | Original bytes | New bytes |
| --- | ---: | ---: |
| `world_walk` | 52,752,600 | 68,520,488 |
| `pace` | 64,936,696 | 69,032,776 |

These sizes are from the first trials. The later window measurements
used temporary builds that could pause for the compositor measurement.
The ordinary walk was 68,903,448 bytes. The priority trial used the
same 68,701,376-byte executable with a switch for the request on both
walks. Build the ordinary examples together in a regular turn.

```sh
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 agentengine turn -- cargo build --release -p agentengine-game --example pace --example world_walk
```

Run each walk and its repeat together in a separate
`agentengine turn --quiet --strict`. Discard an incomplete pair. For
headless runs require the strict check to pass. For visible runs keep
the window on one screen and record the compositor's work as well.
The fixture generates its own map with seed 7. Each run starts with 46
setup ticks. The exact runs warm up with two pictures at 1920 × 1080.
The window calibrates the processor before starting its clock and draws
through setup. For a short pair use 1,200 more ticks per run. This gives 20 seconds of
walking per run at 60 Hz, leaving time in a minute for setup and loading.

```sh
walk=target/release/examples/world_walk
"$walk" plain --map --rooms --hz 60 --every 1 --ticks 1200 --write plain.json
"$walk" town --map --rooms --hall pieces --scan pieces --hz 60 --every 1 --ticks 1200 --write town.json
"$walk" plain --map --rooms --hz 60 --every 1 --ticks 1200 --window --frame-log plain.csv --write plain-window.json
"$walk" town --map --rooms --hall pieces --scan pieces --hz 60 --every 1 --ticks 1200 --window --frame-log town.csv --write town-window.json
```

For each repeat give the outputs new names and add
`--against` with the matching first JSON file. Check the final state
hash across both modes of each route. For repeatability, the second CPU
p95 must differ from the first by less than 10%. Check the tick or picture rate
alongside it. A late exact tick starts as soon as the previous one finishes.

For the cost of a cell change, run the complete town route at full speed.
This draws once every 60 ticks and at leg boundaries. Keep its step times
separate from the paced runs.

```sh
"$walk" town --map --rooms --hall pieces --scan pieces --every 60 --write town-steps.json
```

## Reading the numbers

- Before each measured picture the drawing thread runs 100,000 iterations
  of the same dependent integer operations. After 64 warmups, the
  seventh fastest of 64 samples defines full speed. The report gives
  the median duration of this work in nanoseconds and 100 times the
  reference duration divided by that median. This probes the speed of one thread. It cannot identify the
  core or measure its clock frequency. A sustained run can exceed 100%
  if the thread ran faster than during calibration.
- Both `world_walk` and the timing comparison in `pace` reject a difference
  over 15% in that percentage or in the absolute work rate. Measure both
  builds with the probe. For walks, also match the route, settings,
  final state and, for a window, one stable display configuration.
- `cpu` runs from composition through submission of the picture graph.
  The window also retrieves the resulting texture view in that time.
  It excludes the fixed work, simulation and waiting for timestamps.
  `stream` covers selecting and preparing pages and cells. `lists`
  builds draw lists. `materials` creates or patches materials. `upload`
  includes copying queued resources and preparing world and assembly
  buffers. `record` encodes scene passes. `submit` sends the graph.
  `rest` includes composition and the remaining work. The seven intervals
  sum to each picture's CPU time. Their percentiles need not add up.
- `cpu_lists_changed` includes only pictures that built new lists.
  `step_cells` counts simulation ticks with arrivals or departures.
  The two can differ when the renderer spreads an upload over pictures.
  `extra_step_p99_ms` subtracts ordinary step p99 from cell step p99.
- For an exact picture, `gpu` spans the first to the last GPU timestamp
  and `work` is the longer of CPU and GPU time on that picture. Both
  require GPU timestamps. `through_wait` includes waiting for readback.
- The window runs at the display's pace. It may submit several pictures
  for one tick or skip ticks. `displays` records the physical picture and
  scene sizes followed by the refresh period in nanoseconds. `gap`
  measures successive calls returning from presentation. This includes
  the effects of acquiring the surface, the simulation, the fixed work,
  the final copy and logging. It cannot say when a pixel lit up.
- For each gap between route pictures at the same known refresh rate,
  round to the nearest whole number of refresh periods and count the
  excess over one. The sum estimates missed refreshes. The CSV leaves
  `missed` empty for a first frame or a changing or unknown period.
  When there are no usable gaps the summary gives `null`. Variable refresh
  and buffering can make this estimate imprecise.

## First trials

The headless test checks that the seven intervals cover the picture,
that the renderer agrees on which lists changed and that measuring leaves
the state and pixels unchanged. Two pairs of short plain runs reached the
same state after 1,200 ticks. Each exact run drew 1,200 pictures, including
10 with changed draw lists. The simulation recorded 96 ticks with cell changes.

Both pairs exceeded the limit on other work, at 1.8 and 0.7 processors
on average. We excluded their timings. Preparing shaders can keep the
system compiler busy during the walk. In the next trials we separated
preparation from the walk.

## Repeating the same walk

On 29 December we ran two copies of the release example at `d89aeeb4`
on the same Mac. In a temporary build we paused both copies after
preparing shaders and drawing one picture. Each pair then took one
strict turn, with the two walks running one after the other. This
kept the example's own clocks and comparison, including the check
on processor speed. We also compared the individual picture logs.

### Exact pictures

The extra draw came after setup and before the two ordinary warmups
and processor calibration. Each pair took 40 seconds. Other processes
used 0.2 processors on average in each turn. All four walks stayed
between 59.99 and 60.00 ticks per second, without waiting for cells
or compiling new pipelines. The plain used 211 pipelines and town
used 191.

Times are **median / p95 in milliseconds**. A change means the
renderer rebuilt draw lists. The processor column gives the speed of
the fixed loop as a fraction of its calibrated speed.

| Run | Pictures | Processor | CPU | Changes | CPU on a change | GPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain 1 | 1,200 | 58.2% | 2.070 / 2.941 | 10 | 7.272 / 10.823 | 8.206 / 13.958 |
| Plain 2 | 1,200 | 59.8% | 2.126 / 3.053 | 10 | 6.888 / 10.116 | 7.712 / 13.850 |
| Town 1 | 1,200 | 45.7% | 2.216 / 3.414 | 14 | 2.778 / 5.061 | 5.968 / 10.178 |
| Town 2 | 1,200 | 42.9% | 2.216 / 3.355 | 14 | 2.624 / 5.255 | 6.078 / 10.166 |

CPU p95 changed by +3.79% on the plain and −1.73% in town. Both
repeats met the 10% limit. The two plain runs finished at state
`f2c8661b01db196f` and the town runs at `9e215cf6c710497a`. The
simulation changed cells on 96 ticks on the plain and 16 ticks in town.

The ten expensive plain pictures are a small sample. With ten
observations, p95 is the maximum. Here are the median CPU intervals
in milliseconds for pictures with changed lists, on the same ticks
in each pair.

| Run | Stream | Lists | Materials | Upload | Record | Submit | Rest |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain 1 | 1.940 | 0.736 | 0.302 | 2.144 | 0.304 | 0.938 | 0.803 |
| Plain 2 | 1.754 | 0.714 | 0.266 | 2.002 | 0.300 | 0.969 | 0.777 |
| Town 1 | 0.414 | 0.112 | 0.000 | 0.526 | 0.152 | 0.475 | 1.108 |
| Town 2 | 0.382 | 0.118 | 0.000 | 0.525 | 0.134 | 0.442 | 1.115 |

On the plain, preparing streamed pages and uploading buffers each
took more than twice as long as building lists. A change aimed at
these pictures needs to measure all three intervals.

### Town at full speed

The same executable then ran the complete town route twice, without
pacing. The example drew on the first tick, every 60 ticks and at
the end of each leg. The pair took 40 seconds with 0.1 other
processors on average.

| Run | Pictures | Processor | CPU | Changes | CPU on a change | GPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Town full 1 | 475 | 99.9% | 2.277 / 4.073 | 98 | 3.434 / 4.617 | 5.997 / 11.324 |
| Town full 2 | 475 | 94.0% | 2.259 / 4.152 | 98 | 3.393 / 4.539 | 5.925 / 11.495 |

CPU p95 differed by 1.93%. Both runs completed all 24,881 ticks
without waiting for cells and ended at `071afc965809fa07`. In each
run 269 ticks changed the set of loaded cells. Their p99 times were
4.118 and 4.051 ms. The slowest such tick took 4.896 ms.

### Visible windows

On macOS, WindowServer presents the window and runs outside the
game's process tree. The strict check counts that work as outside
load. In our first pair on the plain it counted 0.6 processors on
average. Both copies completed the walk, but we had no measurement
of the compositor at idle. We discarded the timings.

For each subsequent walk we left the prepared window open and idle
for three seconds immediately before starting. We measured CPU seconds
used by the same WindowServer process at idle and during play. We
subtracted only the extra CPU seconds above that idle rate, divided
by the length of the whole turn. Idle compositor work still counts
as outside load. The check itself ran unchanged.

We required the remainder to be below half a processor, even allowing
for rounding of the reported time and load. We also checked the other
processes in each walk and required the higher of the two active
WindowServer rates to be less than 1.1 times the lower. This test
applies only to visible walks on this Mac.

On our first attempt with the idle measurement, the strict check
returned 75. It counted 0.7 processors over 49 seconds. Subtracting
15.47 CPU seconds of extra compositor work left 0.38 processors on
average. That average hid a large difference between the walks.
Other work including the idle floor used 0.55 processors in the
first walk and 0.15 in the second. Spotlight alone used 6.64 CPU
seconds in the first. We discarded both timings.

For the next four pairs macOS supplied the same 1280 × 720 pixels at
60 Hz throughout. Each walk advanced 1,200 ticks. The plain used
212 pipelines and town used 192, with no new ones during play.
Both routes reached the same states as their exact runs. Priority A
and B repeated the plain with the order of the request reversed.

CPU and gap are median / p95 in ms. Hz counts pictures per second.
Missed counts estimated missed refreshes. The last column gives
processor use while the window was idle and while we walked.

| Run | Pictures | Hz | CPU | Gap | Missed | WindowServer idle / playing |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain 1 | 1,165 | 58.40 | 2.869 / 3.793 | 16.657 / 18.245 | 37 | 0.023 / 0.405 |
| Plain 2 | 1,189 | 59.61 | 2.904 / 3.721 | 16.648 / 17.622 | 14 | 0.043 / 0.400 |
| Town 1 | 1,195 | 59.81 | 2.401 / 3.483 | 16.613 / 18.005 | 4 | 0.023 / 0.406 |
| Town 2 | 1,197 | 59.90 | 2.454 / 3.496 | 16.599 / 18.040 | 2 | 0.043 / 0.402 |
| Priority A ordinary | 1,158 | 58.05 | 2.811 / 4.210 | 16.626 / 18.923 | 46 | 0.026 / 0.404 |
| Priority A requested | 1,151 | 57.69 | 2.893 / 4.122 | 16.623 / 19.196 | 49 | 0.039 / 0.401 |
| Priority B requested | 1,153 | 57.85 | 2.827 / 4.285 | 16.622 / 19.102 | 47 | 0.026 / 0.404 |
| Priority B ordinary | 1,128 | 56.54 | 2.854 / 4.554 | 16.609 / 32.230 | 70 | 0.039 / 0.399 |

The ordinary repeats differed by −1.90% in CPU p95 on the plain and
+0.37% in town. Both met the 10% repeatability limit. On the plain,
ten pictures in each walk rebuilt lists. Their median CPU times were
8.54 and 9.48 ms. In town, 17 pictures rebuilt lists in each walk
and the corresponding medians were 3.55 and 3.68 ms.

The table below keeps the exit code from the strict check. It counted
the compositor, so three turns returned 75. The tool rounds processor
use to one decimal place. Values just above and below the limit can
both print as 0.5. Above idle is the extra work of WindowServer over
the whole turn. Other includes its idle rate. The upper bound allows
for rounding of both time and processor use. Difference compares the
two active WindowServer rates.

| Pair | Exit | Seconds | Outside | Above idle | Other | Upper bound | Difference |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Plain | 75 | 49.0 | 0.5 | 0.316 | 0.184 | 0.237 | 1.088% |
| Town | 75 | 49.0 | 0.5 | 0.317 | 0.183 | 0.236 | 0.961% |
| Priority A | 0 | 49.0 | 0.5 | 0.316 | 0.184 | 0.237 | 0.579% |
| Priority B | 75 | 49.0 | 0.5 | 0.315 | 0.185 | 0.238 | 1.277% |

After accounting for the compositor, the largest average for any
single walk was 0.241 processors or less. We used all four pairs
under the window rule. Only priority A also passed the strict check.

### Requesting interactive priority

In both orders, the thread already reported the interactive class
(`0x21`) before the request. The class stayed the same immediately
afterwards and at the last setup tick on both walks. The request
succeeded but gave us no difference in scheduling class to measure.
Even with identical classes, the gap p95 in the last walk reached
32.23 ms. These runs give no reason to add a priority request to
the player.

## A navigation update on a streaming tick

We replayed each route on three release builds. The reference was
`d89aeeb4`. The second combined cell arrivals and scenery edits into
one join. The third also reused local islands, shared borders and link
attachments, and examined changed scenery names between full scans.
All three had the same temporary timer around the walk input update.
We recorded the duration of that part and the duration of the complete
tick separately. The test clocks lived outside the navigation crate.

### Replays and saves

For each route we compared the simulation hash after every tick, then
saved, stepped once more and restored. Both new builds also loaded the
reference save. All 75,674 tick hashes matched the reference in both
builds. Each complete save matched byte for byte.

| Route | Ticks including 46 setup ticks | Final state | Save bytes |
| --- | ---: | --- | ---: |
| Plain | 50,747 | `c7bf2daa73598a1e` | 311,854 |
| Town | 24,927 | `071afc965809fa07` | 990,357 |

A smaller test used 25 central cells of 48 metres each, ten prepared
edge cells and 32 moving obstacles. It saved each of 269 states for
three schedules of arrivals, obstacles and both together. All three
builds loaded all 807 reference saves, for 2,421 successful restores.
On 113 mixed steps both the cell arrival and the edit advanced the
version, as they did with separate calls. A separate test compared
the graph against a full rebuild on 256 seeded sequences of eight
steps, reversing the arrival order and checking the paths as well.

### Where the time went

Each comparison used its own run of the reference on the same Mac in the same
strict turn. The town walk ran as fast as possible, drawing once every
60 ticks and at the endpoints. The two turns took 39 and 40 seconds. Other processes used
0.1 and 0.1 processors on average. All four runs ended at
`071afc965809fa07` after 24,881 measured ticks.

We sorted each run by the time for a whole tick. The last three columns
are means for the slowest 5% of the changing ticks in that run. All
times are in milliseconds. The p99 column covers all ticks in the row.

#### Arrivals or departures

| Pair | Build | Ticks | Tick p99 | Slow ticks | Navigation | Other work | Whole tick |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One join | Reference | 269 | 4.087 | 14 | 2.357 | 1.538 | 3.896 |
| One join | One join | 269 | 3.966 | 14 | 2.124 | 1.548 | 3.672 |
| Local joins | Reference | 269 | 3.967 | 14 | 2.371 | 1.505 | 3.875 |
| Local joins | Local joins | 269 | 3.739 | 14 | 2.080 | 1.532 | 3.612 |

#### Ticks with an arrival

| Pair | Build | Ticks | Tick p99 | Slow ticks | Navigation | Other work | Whole tick |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One join | Reference | 150 | 4.559 | 8 | 2.705 | 1.316 | 4.020 |
| One join | One join | 150 | 3.982 | 8 | 2.356 | 1.357 | 3.713 |
| Local joins | Reference | 150 | 4.581 | 8 | 2.720 | 1.316 | 4.035 |
| Local joins | Local joins | 150 | 3.739 | 8 | 2.338 | 1.316 | 3.654 |

### What the single join buys

On ticks with arrivals or departures, joining once saved 0.233 ms of
navigation in the slowest group. The 99th percentile for the whole
tick fell by 0.121 ms. The goals were 0.6 ms for navigation in this
group and 2.5 ms at the 99th percentile. Both builds missed both
goals. We kept the single join. A check added after measurement also
preserves the error for too many areas on arrival, even if an edit on
the same tick would immediately remove one.

### What remains after building the tiles

We instrumented the local joins experiment separately. The new timers
covered 73,682 intervals on 1,929 ticks of the same route. We measured
wall time while any fresh tile was under construction, counting two
overlapping builds only once. Thirteen of the slowest 14 changes built
76 fresh tiles in total. Their mean wall time over all 14 changes was
1.141 ms. Adding up the time on each worker would have given 5.484 ms.

What if all fresh tiles were ready when needed? We subtracted their
construction time on **every** changed tick, sorted the shortened
ticks again and took the slowest 14. The last column below is an
estimate. It assumes that other work stays the same and that handing
over the results costs nothing.

| Part of a tick, mean ms | Measured | With fresh builds removed |
| --- | ---: | ---: |
| Construct tiles | 1.141 | 0.000 |
| Other worker and cell work | 0.306 | 0.303 |
| Look for changes in the scenery | 0.312 | 0.340 |
| Copy ground pieces and apply edits | 0.098 | 0.109 |
| Join tiles and update the graph | 0.132 | 0.140 |
| Hash the ground | 0.117 | 0.134 |
| Other navigation work | 0.014 | 0.015 |
| **Navigation** | **2.120** | **1.042** |
| Map | 0.834 | 0.787 |
| Collider inputs and physics | 0.634 | 0.719 |
| Other work | 0.045 | 0.050 |
| **Whole tick** | **3.633** | **2.598** |

Preparing tiles earlier still leaves about 0.44 ms to save in
navigation. The first places to look are the scan of the scenery,
the work at cell edges and the hash. Any worker result needs a
fixed tick for its use, a check of the inputs then and a way to
build the same ground synchronously if the result is late or stale.

Every one of the 269 changes applied a batch to the map and
synchronized the prepared colliders. Together these took 0.856 ms
at the median and 1.143 ms at p90. The cost depends on the batch.
For the 211 batches with exactly 198 entities the median was 0.843 ms.
Of the 269 changes, 213 needed neither a scenery scan nor a join.
On those ticks navigation itself took only 0.001 ms at the median.
On tick 11,002, restoring four tiles involved no fresh build at all.
The rest of the tick alone took 3.021 ms, including 2.373 ms to
apply map state.
