# Editing an outdoor scene and drawing it on a 4K display

27 December 2026 · macOS 27.2.1, Apple M5 Pro, 18 CPU cores, 64 GB, AC power.
Rust 1.100.1 in release mode with the system allocator. The reference is `1488cc894eac`.
These measurements use the two balanced starts from the [walk study](2026-12-27-environment-rendering.md).
The memory tests run without drawing or sound. The display tests use Metal.

## Repeated edits, saves and recordings

After 28 edits the woodland process occupied 113 MiB, down from 1,105 MiB.
The biggest difference came from changing how large byte buffers grow. I first changed
physics and reflection, then added the game and simulation changes. The intermediate build
showed the need to check recording separately.

| Start | Operation | Count | Growth before | State buffers only | Both changes | Time before | After | p95 before | After |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| grove | Edit | 28 | 991.14 | 1.55 | 1.09 | 58.28 | 55.54 | 59.81 | 56.16 |
| grove | Save | 28 | 1003.69 | 21.13 | 21.08 | 55.61 | 53.55 | 57.96 | 55.42 |
| grove | Record | 13 | 1217.21 | 936.88 | 106.92 | 73.70 | 65.57 | 77.37 | 70.55 |
| headland | Edit | 28 | 308.13 | 0.75 | 0.78 | 42.00 | 40.44 | 42.29 | 40.88 |
| headland | Save | 28 | 244.58 | 15.45 | 15.48 | 38.42 | 37.24 | 38.74 | 37.74 |
| headland | Record | 13 | 304.81 | 297.99 | 80.58 | 47.73 | 46.55 | 50.74 | 53.39 |

Growth in MiB is the difference in `TASK_VM_INFO.phys_footprint` from just before the first
operation to just after the last. Time in ms is the median and nearest-rank p95 per run.
Each entry is the median over the three warm runs. With 13 recordings, p95 is the maximum.
That tail got slower for headland. A working set stays resident with the changes. For instance,
in the second grove recording run the process went from 113 MiB to 192, then 219 MiB after
two exports, and remained at 219 MiB through export 13. A footprint includes allocator behavior.
It cannot tell how many bytes of live Rust objects remain.

A separate check using only a byte vector built and dropped 48 times reproduced the problem on this
machine. Filling 15 MiB in chunks of 1 KiB with `extend_from_slice` left 725 MiB in the process.
Copying to a fresh vector when doubling capacity from 1 MiB or more left 32 MiB.
Allocating all the space at once left 16 MiB. Do not assume those amounts on another system.

### Method

Each process plays two trips, with an edit between them so that the second recording starts with
all the collision geometry. Each trip walks to the water and then stands still while the light
changes. Check the contact and wading counts. Start measuring after those trips.

- **Edit** times `Play::game_mut` and a reset tick. Play the trip again before sampling memory.
- **Save** times `reflect::save` in memory, with no file write inside the timer.
- **Record** times `Play::record` writing a complete replay to the same file on disk.

Run each operation in its own process, in that order. Alternate the order of builds from one
round to the next. Run four rounds. The first edit process for each fresh start builds the
asset cache. Leave round one out of the table. For all 1,656 operations across 72 processes,
ticks, state hashes, cue counts and reported byte counts matched across builds. So did the
SHA-256 digests of every final save and replay. Saves were 14,953,112 and 11,343,905 bytes for
grove and headland. Replays were 29,983,878 and 22,725,468 bytes.

### Reproduce

Use a Mac with the command line tools and Python 3.9 or newer. Outside the repository set
`ENGINE` and `BEFORE` to the absolute paths of the current and reference checkouts.
Use the CLI from the current checkout on PATH. The [driver](../../tools/editing/measure.py)
creates new games and compiles the probe as an example beside each generated main. Use the same starting templates for both builds so a later
change to a prefab or menu cannot change the workload. The original measurements used the same probe as the main executable and alternated builds each round.
This shorter reproduction groups runs by build. It checks every warm result against the first.

```sh
python3 "$ENGINE/tools/editing/measure.py" previous --engine "$BEFORE"
python3 "$ENGINE/tools/editing/measure.py" current --engine "$ENGINE" --templates "$BEFORE"
for start in grove headland; do
    cmp "previous/$start/checks.json" "current/$start/checks.json"
    cmp "previous/$start/cold/manifest.json" "current/$start/cold/manifest.json"
    diff -qr "previous/$start/cold/blobs" "current/$start/cold/blobs"
done
```

The CSVs include the starting footprint, resident size and all subsequent samples.
The cook runs in a separate process with its own output directory. It leaves the game's cache cold.

## Display

The woodland walk needed a lower ceiling on scene size than the walk by the sea. The two
balanced presets now stop at 1296p for grove and 1440p for headland. Economy stops at
1080p. High keeps the window size. The menu stays at full size in every case. A player can
choose Native in the pause menu. Existing games retain their settings.

At 3840 × 2160 output, the number of frames above 1000/60 ms fell from 6,089 to 10
out of 8,457 on this machine with the two balanced ceilings. A fixed ceiling trades distant
detail for time. Look at thin branches above the path, the lamp balcony and the ropes along
the headland. Enlargement cannot recover a missing strand. Try the intended display,
movement and GPU before picking a setting for another game.

| Start | Scene | CPU p95 | GPU p95 | Enlarge p95 | Work p50 | Work p95 | Range of p95 | Work p99 | Max | Over |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| grove | 2160p | 1.94 | 24.37 | 0.00 | 21.26 | 25.89 | 25.47–25.91 | 26.49 | 29.31 | 3,903 / 3,960 |
| grove | 1440p | 1.88 | 15.36 | 0.58 | 14.20 | 17.05 | 16.92–17.09 | 17.41 | 19.08 | 385 / 3,960 |
| grove | 1296p | 1.93 | 13.92 | 0.57 | 13.05 | 15.48 | 15.43–15.51 | 15.83 | 17.60 | 10 / 3,960 |
| grove | 1080p | 1.82 | 11.79 | 0.56 | 11.33 | 13.35 | 13.31–13.37 | 13.60 | 15.31 | 0 / 3,960 |
| headland | 2160p | 0.98 | 22.18 | 0.00 | 16.52 | 22.77 | 22.76–23.21 | 23.06 | 23.89 | 2,186 / 4,497 |
| headland | 1440p | 0.87 | 12.97 | 0.58 | 9.96 | 13.60 | 13.47–14.08 | 13.78 | 15.41 | 0 / 4,497 |
| headland | 1296p | 0.80 | 11.28 | 0.57 | 8.79 | 11.86 | 11.86–11.88 | 12.03 | 14.17 | 0 / 4,497 |
| headland | 1080p | 0.80 | 9.20 | 0.56 | 7.29 | 9.76 | 9.75–9.79 | 9.92 | 14.01 | 0 / 4,497 |

Times are in ms. Work for one tick adds simulation, composition and recording to the time
of the whole GPU frame. It excludes presentation and waits. The GPU time includes enlargement
when used. Percentiles use the nearest rank within a run. Use the middle of three runs for
each column except the range, maximum and count of misses, which include all runs. Each
selected height met the p95 target in all three runs. At 1440p the grove missed the target
in all three, with 385 over-budget frames in total. This prompted the extra test at 1296p.

### Load and repeated measurements

The table covers 24 sessions on one machine. The host used 1.5 to 1.8 of its 18 processors
on average during individual sessions. I recorded CPU tick deltas with `host_statistics`.
The check for light load was at most five processors on average and under 60% of one
processor used by the compiler in the samples immediately before and after each run.
It cannot exclude brief interruptions or other GPU activity. The 24 low-load trials were the first 24 attempts in this set.

An earlier 1080p trial had five consecutive misses in grove, ticks 878 through 882 on the
third return walk, reaching 21.37 ms. In a second set with heavy builds overlapping some
runs, the three 1080p p95 values for that walk ranged from 15.39 to 21.27 ms. At 1440p on
the coast they ranged from 13.53 to 20.30 ms. This matters when editing during a build.
One incomplete measurement after running out of disk space was restarted with a new log.

### Reproduce the display test

Start with an empty directory outside the repository, with `ENGINE` set as above and
the current CLI on PATH. Use a new process each time. Keep other GPU and build jobs clear.
The [walks](2026-12-27-environment-rendering.md#time-in-motion) use the same inputs as the
earlier study. The first 60 drawn ticks in grove and 45 in headland warm up each run.

```sh
agentengine new grove --start grove --quality balanced
agentengine new headland --style naturalistic --quality balanced
for round in 1 2 3 4 5 6; do
    case "$round" in
        1) heights="0 1080 1440" ;;
        2) heights="1080 1440 0" ;;
        3) heights="1440 0 1080" ;;
        *) heights=1296 ;;
    esac
    for height in $heights; do
        for start in grove headland; do
            (cd "$start" && python3 "$ENGINE/tools/measure-environments.py" "$start" \
                ".x/display/$round/$height" --display-height 2160 --render-height "$height")
        done
    done
done
```

The [driver](../../tools/measure-environments.py) checks the internal size after each group
of at most 60 frames and the presence or absence of enlargement in each frame. Use zero to
force native. Omit `--render-height` to measure the game's own choice. The result distinguishes
the output `size` and measured `scene_size` even when the player leaves the setting alone.

All 33,828 scored frames and all warm-up frames passed the size and enlargement checks.
I compared the saved state and interaction replies in `engine.jsonl` across all sizes.
The three grove state hashes, player transform and contact count matched. On the coast the
contact and wading counts matched. All interaction checks passed. These timed runs use the
earlier balanced scenes with explicit player settings.

In six more runs I left the player setting unset in fresh balanced projects. Each frame
used the intended internal resolution. Output was 3840 × 2160 throughout.

| Start | Measured scene | Work p95 in three runs, ms | Frames over 1000/60 ms |
|---|---|---|---:|
| grove | 2304 × 1296 | 16.16, 15.52, 15.52 | 23 / 3,960 |
| headland | 2560 × 1440 | 14.28, 13.50, 13.56 | 1 / 4,497 |

### Compatibility

Six generated projects passed 54 checks across loading, pausing, resizing, restarting
and restoring. I also recorded the same routes at 1280 × 720 three ways. First I used
the earlier games on the earlier engine. Then I rebuilt those games against the changed
engine. Finally I generated new games. The numbers below count exact matches out of
57 frames across all three quality levels of both starts.

| Change | Cameras | PNG files | State hashes |
|---|---:|---:|---:|
| Engine alone | 57 | 8 | 38 |
| Templates alone on the new engine | 57 | 56 | 19 |
| Both | 57 | 8 | 0 |

The old balanced recordings replayed to a win. The engine-only state differences are all
on high. That preset explicitly requests the high shadow filter, which previously was
the default and therefore absent from the saved sky. With the new templates the balanced
and economy ceilings enter the state even on a smaller display. The one template-only
image difference affected 525 pixels in a coastal economy frame, 15 by more than eight
levels in any color channel. These checks do not establish that an earlier recording
works after changing its project settings.

On the separate pace fixture, the whole-program check passed its 5% threshold. In two
measurements the GPU ratio to fixed work increased by 0.61% and 0.91% with 2.9% and
0.5% measured noise respectively. In the second run the paired changes were −0.5% for
CPU frame time and +0.8% for GPU frame time. Against the count fixture
from `06bf240` the 59 pipelines, state at 100 ticks and eight pictures matched. The earlier
build's shadow changes had altered some of these pixels. The default keeps the old sample pattern and back-face handling.
Choose a shadow quality explicitly to try the new filter.

I also repeated the earlier visual check against `06bf240`. All 180 PNGs from
`unchanged` matched byte for byte across display, AgX and neutral. So did all three
views each of `adventure` and `islands`. This includes the two island views that had
changed in the [earlier test](2026-12-27-environment-rendering.md). It covers Metal
on this machine. Windows was type checked only.
