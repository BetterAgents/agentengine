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

The priority trial uses a temporary copy of the walk with a switch for
the request. Both arms use the same 68,551,072-byte executable.
Build the ordinary examples together in a regular turn.

```sh
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 agentengine turn -- cargo build --release -p agentengine-game --example pace --example world_walk
```

Run each walk and its repeat together in a separate
`agentengine turn --quiet --strict`, with the window visible on one
screen. Discard a pair if other processes used more than half a
processor on average or the turn expired before the pair finished.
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

## Measurement status

The headless test checks that the seven intervals cover the picture,
that the renderer agrees on which lists changed and that measuring leaves
the state and pixels unchanged. Two pairs of short plain runs reached the
same state after 1,200 ticks. Each exact run drew 1,200 pictures, including
10 with changed draw lists. The simulation recorded 96 ticks with cell changes.

**There is no accepted timing baseline yet.** Both pairs exceeded the limit
on other work, at 1.8 and 0.7 processors on average. We excluded their
timings. The four paired walks and a macOS priority trial need a quiet
machine. The trial requests `QOS_CLASS_USER_INTERACTIVE` on the
frame thread for the plain window walk, with the same program in both
orders. Keep the normal scheduling policy unless the request lowers
CPU p95 by at least 15% in comparable runs.
