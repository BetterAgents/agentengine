# Outdoor starts after updating the engine base

27 December 2026 · macOS 27.2.1 · Apple M5 Pro · Metal · AC power

The [first pass](2026-12-27-environment-rendering.md) used `06bf240`.
The [second pass](2026-12-27-environment-editing.md) measured editing and resolution.
Here I put the combined changes on `6dae0eb`, which includes a correction for meshes
without tangents on Direct3D. I checked for image changes on Metal, then measured the
games' own settings. Frame times in the tables are in milliseconds.

## Same pictures

| Comparison | Matches |
|---|---:|
| Display, AgX and neutral against the original `unchanged` fixtures | 180 / 180 |
| Title and two views of each of `adventure` and `islands` against the originals | 6 / 6 |
| Camera, state and PNG on the two outdoor routes in all three qualities, before and after updating the base | 57 / 57 |
| Load, menu, native, smaller, restored and dusk images on those six starts | 36 / 36 |

These are byte comparisons. Each project passed its own tests. The route comparisons ran
without `--compare-art` and reported no failed or unknown checks. I also asked for the
scene size at nine points in each project, changing the setting from Game to Native,
then to 720p, restarting and returning to Game. A file match here says nothing about
an untested art style or a different graphics API. Windows was type checked only.

## Time in motion

I measured each new balanced project three times in a fresh process at 3840 × 2160 output
with no player resolution override. In the middle round the coastal walk went first.
The internal 3D size was checked from the running game. For each scored tick, work is
the sum of simulation, composition, recording and the whole GPU interval. It includes
enlargement. It excludes the warm-up, a real window, presentation and sound.

| Start | Internal size | Work p95 by run | Frames above 1000/60 ms by run |
|---|---:|---:|---:|
| grove | 2304 × 1296 | 15.54, 15.53, 15.72 | 3, 3, 4 of 1,320 each |
| headland | 2560 × 1440 | 13.53, 13.61, 13.53 | 1, 0, 0 of 1,499 each |

Eleven of 8,457 scored frames exceeded the budget. The earlier check on newly generated
games found 24. These are small counts, sensitive to other activity. They do not establish
a speedup from updating the base. See the [resolution study](2026-12-27-environment-editing.md#display)
for the controlled comparison with native resolution and slower settings.

Run these commands from a fresh folder outside the engine with the new CLI on the path
and `ENGINE` set to the engine folder. For another quality choose a new game name and
include `--quality economy` or `--quality high`. Use a new measurement folder for each run.

```sh
agentengine new grove --start grove
agentengine new headland --style naturalistic
(cd grove && agentengine critic --route spring --release --out .x/route --check)
(cd headland && agentengine critic --route crossing --release --out .x/route --check)
for start in grove headland; do
    (cd "$start" && python3 "$ENGINE/tools/measure-environments.py" "$start" .x/run-1 --display-height 2160)
done
```

For an independent check in a real window see [how to log submissions](../Faster.md#how-often-does-a-game-send-a-picture-to-a-window).


## A real window

I replayed the first part of the same `grove` recording with sound off in fresh player
processes. The queue began at one. The game and window were 1280 × 720 on a 60 Hz
display. `--frame-log` recorded the time between consecutive submissions and the wait
for each drawable. Count a gap only if both ends are in the indicated tick range.
A late gap here is **over 25 ms**, different from the offscreen work budget. The burst
is the longest consecutive sequence of those gaps. The last column counts requests for
up to two pictures in flight among the measured intervals.

The previous rule responds to a moving average of missed refreshes. The earlier switch
can also respond to three consecutive intervals of 1½ to 2½ refreshes, each with at least
one refresh spent waiting for a buffer. The later retry changes only what follows a
failed return to one. A faster display with a period of 12 ms or less can always use one.

| Ticks | Rule, in order | p95 | Late / gaps | Burst | Two ahead |
|---|---|---:|---:|---:|---:|
| 30–419 | Original | 33.69 | 43 / 345 | 21 | 284 |
| 30–419 | Earlier switch | 18.07 | 9 / 379 | 3 | 358 |
| 30–419 | Earlier switch | 18.27 | 8 / 381 | 3 | 332 |
| 30–419 | Original | 33.49 | 42 / 348 | 20 | 269 |
| 30–899 | Earlier switch | 18.03 | 17 / 852 | 3 | 812 |
| 30–899 | Later retry | 17.86 | 10 / 858 | 3 | 819 |
| 30–899 | Later retry | 17.76 | 7 / 862 | 3 | 817 |
| 30–899 | Earlier switch | 17.91 | 15 / 853 | 3 | 770 |

I kept both changes. In the short runs, the number of gaps over 25 ms fell from 85 of 693
to 17 of 760. The longest run fell from 21 consecutive gaps to 3. Then the longer runs
isolated the retry. The extra delay cut 14 changes of queue length to 6 and the
count of long gaps from 32 of 1,705 to 17 of 1,720. The share requesting two increased from
92.8% to 95.1% in that test. Some stalls remain after the shorter queue returns.

Two ahead can make input visible later. This is a request to the graphics API. The
measurement includes application and buffer waits, and writes one line per picture.
It cannot tell when the panel showed the frame or when the player saw a response.
The first two app launches had more background activity. A larger sample on other
systems is needed before generalizing. All players used the same input recording.

A short queue is tried after 240 consecutive pictures with spare time. With the
later retry, if the same blockage returns within 30 pictures, wait at least 960
pictures before the next attempt. A single long tick or three isolated misses do
not trigger the shortcut. The older moving average remains in use for other stalls.

From the new `grove` directory the following gives the input sequence of `routes/spring.toml`.
Use a new file name for each trace. I used the exported Mac executable in place of
`cargo run --release --` for the timed part, with a clean profile for each run.

```sh
first='step 90; step 2; hold w; step 156; step 168; step 111; step 53; step 28'
turn_back='step 30; release w; step 13; send look yaw=180 pitch=11; step 15'
end='hold w; step 369; release w; step 15; press 3; step 174; send look yaw=180 pitch=-7; step 5; press r; step 90'
agentengine run --beside --no-gpu --release --seed 7 \
    "record start; $first; $turn_back; $end; record stop .x/spring.replay; quit"
cargo run --release -- --window --mute --replay "$PWD/.x/spring.replay" --ticks 900 --frame-log first.csv
```

The commands reproduced the 1,321-tick input file byte for byte on this commit.
The recording reaches the goal and restarts, so its final state is running.

## Cost on an existing scene

I ran the release `pace` example with the same machine for both revisions. A second
program built before the change played in alternating rounds with the new one.

The regression check at 1920 × 1080 passed its 5% threshold. The best frame on
the main processor went from 0.508 to 0.510 ms. On the graphics card it went from
2.886 to 2.816 ms. The separate `--card` run normalized to fixed work changed by
−1.47%, within the stated 2% variation for equal programs. I would treat that as
unchanged.

`--count` matched the state after 100 ticks and all eight pictures. This resolves
the mismatch from the [first comparison](2026-12-27-environment-rendering.md#existing-scenes-and-what-changed).
There were 59 pipelines, 76 draws and 114,705 directly submitted triangles in
each case. The regular timing report now reads the complete count from `drawn`,
which adds 56,236 triangles in assemblies to reach 170,941. The underlying
direct count stays available in `work`. A request for the complete count
can wait for the GPU. It is outside the measured loop.

To repeat this check, in a clean checkout of `6dae0eb` run the first two
commands, keeping the files and their companion programs outside that checkout.
Run the remaining three from the changed engine on the same machine.

```sh
cargo run --release -p agentengine-game --example pace -- --write ../outdoor-before
cargo run --release -p agentengine-game --example pace -- --count --write ../outdoor-count
cargo run --release -p agentengine-game --example pace -- --against ../outdoor-before
cargo run --release -p agentengine-game --example pace -- --card --against ../outdoor-before
cargo run --release -p agentengine-game --example pace -- --count --against ../outdoor-count
```
