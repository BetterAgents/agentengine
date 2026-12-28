# Outdoor walks and the cost of changing a level

27 December 2026 · Apple M5 Pro, 18 CPU cores, 64 GB, macOS 27.2.1, Metal, AC power.
Rust 1.100.1, release builds. The comparison for existing content starts at `06bf240485a6`.
The two new [starts](../../kits/start) have no earlier version. They use their own complete input sequences.

## Time in motion

Use **balanced** as the starting point. All twelve median p95 values met the target.
The target is p95 work at or below 1000/60 ms. The last two columns include isolated stalls.
The highest forest setting leaves little margin at 1080p. Check the walk back under the trees.

| Start | Quality | Height | CPU p95 | GPU p95 | Work p50 | Work p95 | p95 range | Work p99 | Peak | Over |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| grove | economy | 720p | 1.68 | 6.88 | 6.57 | 8.45 | 8.42–8.57 | 8.82 | 23.74 | 1 |
| grove | economy | 1080p | 1.76 | 8.34 | 8.03 | 9.98 | 9.97–10.00 | 10.31 | 12.34 | 0 |
| grove | balanced | 720p | 1.69 | 7.99 | 7.82 | 9.50 | 9.45–9.51 | 9.79 | 11.42 | 0 |
| grove | balanced | 1080p | 1.81 | 10.87 | 10.25 | 12.44 | 12.39–12.68 | 12.72 | 14.46 | 0 |
| grove | high | 720p | 1.80 | 10.38 | 10.02 | 11.89 | 11.80–16.44 | 12.20 | 18.80 | 26 |
| grove | high | 1080p | 1.80 | 14.85 | 13.61 | 16.36 | 16.36–16.51 | 16.76 | 17.92 | 79 |
| headland | economy | 720p | 0.95 | 3.26 | 3.37 | 4.12 | 3.82–5.25 | 6.13 | 10.60 | 0 |
| headland | economy | 1080p | 0.78 | 4.56 | 4.27 | 5.12 | 5.11–5.16 | 5.37 | 12.45 | 0 |
| headland | balanced | 720p | 0.91 | 5.60 | 4.68 | 6.26 | 6.14–7.07 | 6.45 | 11.87 | 0 |
| headland | balanced | 1080p | 0.91 | 8.65 | 6.70 | 9.22 | 9.19–9.42 | 9.59 | 12.60 | 0 |
| headland | high | 720p | 0.84 | 7.91 | 6.70 | 8.47 | 8.46–8.49 | 8.64 | 12.92 | 0 |
| headland | high | 1080p | 0.79 | 12.20 | 9.70 | 12.74 | 12.72–12.76 | 12.92 | 15.12 | 0 |

Times are in milliseconds. Each sample adds simulation, composition and recording on the CPU to
the whole GPU interval for that frame. CPU and GPU work can overlap. These sums exclude display
presentation, audio and input latency. Count a sample as over if its sum exceeds 1000/60 ms.
Compute nearest-rank percentiles per run, then take the median of three runs. The range spans
the three p95s. Peaks and counts use all three runs. Percentiles in separate columns need not add up.

The 50,742 timed samples cover six fresh projects, two sizes and three passes on one card.
There are 3,960 samples per grove row and 4,497 per headland row. We kept every timed sample.
For grove, seed 7, advance 30 ticks and draw 60 to warm up. Walk 540, turn 60, walk back 540 and
watch dusk for 180. For headland, seed 27, draw 45 to warm up. Walk 885, look back for 150,
wade 146 and draw 106 in each of three lighting conditions. The resets, steering into the shallows
and interaction checks between sections are untimed. Reproduce the inputs and frame calculations
with the [timing script](../../tools/measure-environments.py). It uses the Python standard library.

From an empty folder outside the engine, with the CLI built from this checkout on PATH, set
`ENGINE` to the absolute path of this checkout. The following uses one quality setting. Use a new
folder for each of `economy`, `balanced` and `high`. Keep other GPU work idle.

```sh
agentengine new pathwalk --start grove --quality balanced
agentengine new seawalk --style naturalistic --quality balanced
(cd pathwalk && agentengine critic --route spring --release --out .x/views --check)
(cd seawalk && agentengine critic --route crossing --release --out .x/views --check)
(cd pathwalk && python3 "$ENGINE/tools/measure-environments.py" grove .x/cost --repeats 3)
(cd seawalk && python3 "$ENGINE/tools/measure-environments.py" headland .x/cost --repeats 3)
```

Each size gets the original answers, commands, per-frame CSV and a summary. Inspect the input
at the peak and look at the corresponding view. The instrumented route and the picture review
are separate runs. A passing assertion cannot assess whether a view looks good.

## Restart and edit

A replay that used the pause menu exposed a slow tick. Reusing immutable collision shapes on
matching content and calling `start.prepare_collisions(&world)` during loading moves work
to the start. These separate CPU measurements compare the initial implementation of each
new start with preloading and reuse, using the same exported assets and player code.

| Start | Load median, ms | First tick median, ms | Restart p95, ms |
|---|---:|---:|---:|
| grove | 5.523 → 48.023 | 45.613 → 4.538 | 38.280 → 1.901 |
| headland | 2.784 → 42.962 | 41.378 → 3.811 | 38.892 → 2.255 |

After warm-up, five interleaved launches each exercised six restarts by key and six by menu.
Each of 60 restart measurements per case is the worst of the restart and the next two ticks.
State hashes matched. Loading excludes window and GPU startup. Only games that request the
preparation pay for that step. A separate terrain trace found repeated decoding of a texture's
last mip during grass placement. Caching its color until the input changes removed that work.

After the first grove review, changing the sun energy from 4.84 to 3.24, to 5.60 and back to 4.84
took 4.40, 4.53, 4.35 seconds respectively through a new ten-view report. Allow state changes
with `--compare-art` only for the two deliberate edits. A strict comparison after undo matched
every image and state. The six unmodified route reviews covered 57 views. Both balanced starts
also reached their goal when replayed from an extracted Apple silicon export.

An evening-to-day reset left some of the previous scene's particles visible. Calling
`step.cut_all()` now clears that visual history. A comparison before and after this correction
kept all 57 simulation hashes and 54 pictures identical. Only the three forest reset views
changed. Switching an emitter off without a cut still lets existing particles finish.

## Memory across repeated crossings

As a separate check, keep a release game open without a window, draw at 1280 × 720, enter a
wet area, switch to the third light and stop. Repeat the sequence 20 times in the same process,
resetting with R between runs. The first grove crossing used W for 540 ticks. For headland, hold W
for 256 ticks, adding A for ticks 66–110. Each cycle settles for 60 ticks and draws 30 frames at
the start, 60 at the end of walking and 12 after the light changes. The light switch follows 24
stationary ticks and gets 105 more before those 12 frames.

| Balanced | End of cycle 1 | End of cycle 15 | End of cycle 20 | Pipelines | View allocations |
|---|---:|---:|---:|---:|---:|
| grove | 466.55 | 482.23 | 482.64 | 170 | 1 |
| headland | 483.86 | 494.16 | 494.31 | 132 | 1 |

Memory is process resident size in MiB from `ps -o rss` on macOS. Pipeline and view counts were
constant at all three checkpoints in all cycles. Growth slowed over the last five cycles.
These samples exclude peak allocation and cannot establish the absence of a leak. Resident size
does not measure total GPU use. Contacts repeated every cycle, including four wet steps of 30 in
grove and five of 13 in headland. The light changes added no steps while stationary.

## Existing scenes and what changed

Against the original build, [pace](../../crates/game/examples/pace/main.rs) passed the 5% time
check at 1920 × 1080. Processor medians were 0.546 → 0.542 ms. The paired change was -0.4% with 1.5% estimated noise.
Graphics card medians were 2.949 → 2.861 ms. The paired change was -3.0% with 0.2% estimated noise.
The separate `--card` comparison with fixed work reported -2.04% with 0.5% noise.
Use `--write FILE` before the change, `--against FILE` afterwards and a second file for `--count`.
The paired change compares the fastest tenth of each round. It can differ from the change in medians.

**The picture equality check in `--count` failed.** The simulation matched. The direct draw
counts stayed at 76 calls, 114,705 triangles and 59 pipelines. The full counter now includes
56,236 indirectly drawn triangles in that view. Shadow filtering changed the image. In eight
960 × 540 frames of the same fixture, 15,834 pixels changed and 722 differed by more than
eight levels in a channel. All 722 darkened. Restoring the previous shadow receiver average
left six pixels differing by one. Restoring the full previous soft-shadow include matched exactly.

The `unchanged` example produced 180 byte-identical files across display, AgX and neutral.
Three 1280 × 720 captures of `adventure` matched. For `islands`, 1 of three matched
exactly, 407 pixels differed by more than eight levels and mean absolute channel error
was 0.00237 on a 0–255 scale. This samples two existing starts. It does not establish
pixel identity for all existing games. Windows was type-checked. Direct3D 12 runtime behavior
and frame delivery in a window still need measurements on the target hardware.
