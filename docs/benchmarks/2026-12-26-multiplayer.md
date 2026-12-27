# Multiplayer checks on the Mac mini

26 December 2026. Apple M5 Pro, macOS 27.2.1, Rust 1.100.1. Release unless stated. Other builds shared the
machine. Compare only the two programs in the same run. The load changes from run to run.

## In-memory rooms

Ran [`pace`](../../crates/game/examples/pace/main.rs) at 1920 × 1080 with `--write` on `4208a3e`, then
`--against` after adding `NetPlay`. This measures a game that has no active room. The harness itself
runs in tests. The comparison reported no slowdown above its 5% threshold.

| Work | Before, median | With the harness available, median |
| --- | ---: | ---: |
| First answer | 8.818 ms | 8.719 ms |
| First picture | 155.5 ms | 159.5 ms |
| Tick between pictures | 0.248 ms | 0.248 ms |
| Ticks per second without pictures | 8,392 | 8,499 |
| Picture on the processor | 1.504 ms | 1.511 ms |
| Picture on the graphics card | 6.407 ms | 5.966 ms |

`cargo test -p agentengine-game --lib net::` checks two, three and eight players. The two-player test
compares every byte of the host recordings with and without duplication on the guest's two links. It
then checks 62 hashes offline, including the start and the tick on which both players let go of their keys.

## Replication and messages

Repeated the comparison against the same program from `4208a3e`. No measured slowdown crossed 5%.
The benchmark compares alternating runs. The medians below are from this comparison only.

| Work | Before, median | With replication available, median |
| --- | ---: | ---: |
| First answer | 6.616 ms | 6.583 ms |
| First picture | 104.9 ms | 107.5 ms |
| Tick between pictures | 0.172 ms | 0.173 ms |
| Ticks per second without pictures | 11,226 | 11,044 |
| Picture on the processor | 0.943 ms | 0.941 ms |
| Picture on the graphics card | 7.055 ms | 7.406 ms |

In the room tests, 250 moving roots all received fresh poses within two sample intervals with a limit
of eight packets per interval. A burst of 128 requests filled the receipt window. The next request
succeeded after a tick freed space and all 129 confirmed effects arrived exactly once.

## Prediction and remote poses

Ran the [peers example](../../crates/game/examples/peers.rs) in release mode. Eight independent game
instances, seed 7, 60 seconds of simulated time, a direction change every second, 100 ms round trip.
The second run adds independent uniform ±15 ms jitter, 5% loss and 5% duplication per direction.
Both recordings passed offline replay. There was no drawing, audio device or internet connection.

| Entire room per tick, 3,600 samples | Median µs | p95 µs | p99 µs | Maximum µs |
| --- | ---: | ---: | ---: | ---: |
| Clean | 12.79 | 35.54 | 46.83 | 247.62 |
| Jitter, loss and duplicates | 16.83 | 32.96 | 35.21 | 54.50 |

On the clean link there were no missing inputs, corrections or remote holds. Under loss there were
31 missing inputs, 31 corrections, seven guest updates that had to hold a pose, and at most nine steps
of replay. Neither run recorded late input. Peak queue depth across all datagram links was 56 then 86.
The host sent 80,640 application bytes/s and received 7,559 bytes/s across seven guests in each run.
These counts exclude admission, simulated duplication and transport overhead. For the whole example
`/usr/bin/time -l` reported 25,919,488 bytes maximum resident set and 12,714,560 bytes peak footprint.

One character walking on a single named box, 500 trials from the same checkpoint per row.
This times the static query, including restoring the support and extracting the next checkpoint.
The scene is prepared once. Large levels need their own measurements.

| Query | Median µs | p95 µs | p99 µs | Maximum µs |
| --- | ---: | ---: | ---: | ---: |
| 3D, one step | 2.83 | 2.92 | 2.96 | 13.46 |
| 3D, eight steps | 20.88 | 21.17 | 21.96 | 24.29 |
| 3D, 32 steps | 88.17 | 89.79 | 91.21 | 104.79 |
| 2D, one step | 1.38 | 1.42 | 1.50 | 2.83 |
| 2D, eight steps | 9.71 | 9.96 | 10.29 | 12.46 |
| 2D, 32 steps | 41.58 | 42.79 | 44.21 | 53.00 |

The offline `pace` comparison with prediction compiled in passed the 5% threshold. Medians in the
interleaved runs against the original executable were 7.343 → 7.497 ms to first answer, 120.0 → 127.3 ms
to first picture, 0.198 → 0.200 ms per tick between pictures, 10,193 → 10,242 ticks/s without pictures,
1.176 → 1.150 ms per picture on the processor and 6.496 → 6.218 ms on the graphics card. The benchmark
compares paired runs and reports noise separately.

## Live transport on loopback

The private TLS relay test on macOS admitted seven guests with direct paths disabled. A further
connection received a room-full response. Each guest sent 32 bytes at 60 Hz and received 1,000
bytes at 20 Hz. In 60 ticks the host sent 140,000 application bytes and the guests sent 13,440
combined. The corresponding increases in QUIC transport send counters were 153,426 and 31,117
bytes. These counters include acknowledgements and protocol traffic. They exclude the outer
relay protocol and are sampled over a short interval, so they cannot predict a provider bill.

Reproduce with `cargo test -p agentengine-net --features relay-tests -- --nocapture`. The same
test exercises a relay-assisted connection that selects a direct path. The local relay and its
test certificate exist only in the test process. This does not measure real internet reachability.

With the live adapter available behind `p2p`, the ordinary offline `pace` comparison against
`4208a3e` found no slowdown above 5%. The medians went from 9.410 to 9.573 ms for the first
answer, 174.8 to 169.5 ms for the first picture, 0.256 to 0.256 ms per tick between pictures,
8,120 to 8,039 ticks/s without pictures, 1.589 to 1.585 ms per picture on the processor and
6.036 to 5.925 ms on the graphics card.

## Room tests from the CLI

The example with two players, seed 7, 100 ms round trip and 5% packet loss moved the guest 60
units in 90 ticks. Both peers read 60 at the end. The latest view was for tick 87. No input needed
replacement. The guest sent 1,617 bytes and the host sent 3,240 bytes of application traffic.
Replaying the guest trace matched all 90 frames. The separate host recording verified offline.

With the development tools available, `pace` again reported no slowdown above 5% against the same
original executable. Medians were 9.782 → 9.804 ms to first answer, 187.1 → 176.9 ms to first picture,
0.263 → 0.264 ms per tick between pictures, 7,531 → 7,717 ticks/s without pictures, 1.575 → 1.587 ms
per picture on the processor and 6.725 → 6.181 ms on the graphics card.

## Games from the multiplayer starters

One development build of each 3D game with separate empty target directories, the registry already
on disk and `cargo build --offline --locked`. For the second time, touch `src/state.rs` and run
`cargo run --offline --locked -- --headless --ticks 1`. This includes starting the program. These
are different games, measured while developing the starters, before the final menu and spawn changes.

| Generated game | First build | Edit and run | Development executable, bytes |
| --- | ---: | ---: | ---: |
| Ordinary 3D | 92.40 s | 1.54 s | 62,679,976 |
| Multiplayer 3D | 121.75 s | 2.55 s | 71,255,352 |

On fresh games at `cd09019`, `cargo run --locked -- --export dist` produced the following
Mac applications. Each ran for 120 ticks with `--headless --ticks 120` and refused `--net-test`.

| Generated game | Packaged executable, bytes | Asset pack, bytes |
| --- | ---: | ---: |
| Ordinary 3D | 42,014,848 | 2,340 |
| Multiplayer 3D | 49,765,808 | 2,035 |
| Multiplayer 2D | 49,760,656 | 30 |

`cargo tree --no-default-features --features packaged -e normal` showed no `agentengine-remote` in any
of the three. Only the two multiplayer games included `agentengine-net`, iroh and Tokio. In a separate
ordinary project, `agentengine add move/glide ui/room` and the suggested `p2p` feature preserved the
original tests and passed Clippy for both development and packaged builds.

As a separate check, test entry points built with `--no-default-features --features packaged` loaded
those packs and ran a host and guest in separate processes on loopback. The host sent a fresh invitation
to the guest over a private pipe. In both dimensions, holding right for 60 ticks moved the guest on the
next sample. Both sides saw one confirmed point with no corrections. No development socket was opened.

The [prediction recipe](../recipes/prediction.md) on the two starters with seed 7, 100 ms round trip,
±15 ms jitter and 5% loss reproduced all 114 ticks of the guest trace and verified the host replay.
Guest 2 sent 2,388 bytes in either case and received 10,837 bytes in 3D and 9,277 in 2D. The deepest
replay was nine ticks. In both eight-player tests, player 3 left, player 9 filled the open place and
the host recording and delivered views verified through tick 232.

In eight-player rooms at 0, 50, 100 and 200 ms round trips, capture the views of players 2 and 8 at
tick 25. Do this once at rest, once after both held right at tick 24 and once after disabling prediction
before the same input. In both dimensions the predicted pictures changed on the first tick. At all three
nonzero delays the pictures without prediction were byte-identical to rest. This checks the rendered
frame, without measuring input devices, window timing or display latency.

For a longer run, use eight players, seed 235, 100 ms round trip, ±15 ms jitter, 5% loss and 10%
duplicates. Guest 2 holds right at tick 24. Drop all its traffic from tick 56 to 116, changing from
right to up at 71. Restore its link with 95 ms up and 5 ms down, keeping jitter, loss and duplicates.
Release up at 178. From tick 240, players 2 and 8 repeat right, down, left, up seven times, holding each
for 103 ticks and resting 17. Wait another 120 ticks. The host recording and guest 2 trace reproduced
all 3,720 ticks in each game. Both reported 16 late inputs, 78 substitutions, 54 interpolation
underruns, one resync and six corrections for guest 2. The largest error was 0.6 metres and the deepest
replay eight ticks. The traces were 4,971,887 bytes in 3D and 4,886,556 bytes in 2D.

The offline `pace` comparison with `4208a3e` passed the 5% threshold. Medians were 9.338 → 9.443 ms
to first answer, 192.9 → 201.3 ms to first picture, 0.251 → 0.255 ms per tick between pictures, 8,282 →
8,403 ticks/s without pictures, 1.504 → 1.531 ms per picture on the processor and 5.887 → 5.995 ms
on the graphics card.

## Route changes and full rooms

The [private relay test](../../crates/net/src/peer/tests.rs) also stops the local TLS service after
two endpoints have switched to a direct path. The host must stop issuing invitations, continue exchanging
data with its guest, then issue a working invitation when the relay comes back. The next guest allows
direct paths but has its UDP transports disabled in the test. That connection sends a baseline,
control and datagrams via the relay. The original one remains direct and exchanges control messages.
The check passed ten consecutive runs in isolation. A real firewall can behave differently.

For each starter, two processes on this Mac selected the same active private address from
`Route::lan_addresses()` and used `Route::Lan`. Both reported one point and the guest reported
a direct path with zero corrections. This checks the interface and the bind on one computer.
A pair of machines behind separate routers still needs testing.

Each starter ran four times with one host process and seven guest processes on loopback, using
the packaged features, exported assets and test entry points. The first seven guests waited for a
full roster and their own motors, then held right for 66 local updates. Player 3 left after 115
updates. A fresh invitation admitted player 9, who saw the existing score and moved for five updates.
All 64 guests, including the eight late joiners, moved on the first input sample, observed one
confirmed point and reported zero corrections. Each host recorded exactly one arrival and departure
per guest. Offline replay matched all 1,510 ticks across the eight sessions (187–190 per recording).
Real-time join order and tick counts can vary.

With route recovery enabled on top of `fb90412`, `pace` passed the 5% threshold against `4208a3e`.
Medians were 6.568 → 6.535 ms to first answer, 104.4 → 104.6 ms to first picture, 0.168 → 0.167 ms
per tick between pictures, 11,183 → 11,088 ticks/s without pictures, 0.911 → 0.920 ms per picture on
the processor and 7.089 → 7.119 ms on the graphics card.

## Movement after a guest pause

Two packaged processes on loopback ran each starter at 60 ticks/s, seed 7, using test entry points.
After 18 local updates moving right, the guest stopped stepping. Its network worker and the host
kept running. On resuming, the guest released right and pressed up for one update. Later it held
right again for 44 updates. A successful run needs upward velocity on the first resumed update,
a single reset, one confirmed point on both peers and a matching offline replay.

Before the fix a one-second pause left both guests only 38 host ticks further along on their first
update. The full receive queue had discarded 39 new arrivals. Both guests reset twice. Prediction
returned on update three in 3D and four in 2D. Keeping the latest 64 datagrams reduced this to one
reset, but the guest still discarded a usable motor checkpoint. Installing that checkpoint before
sampling the new input restored prediction on the first update.

| Pause | Host ticks advanced on first update, 3D / 2D | Older datagrams evicted, 3D / 2D |
| --- | ---: | ---: |
| 250 ms | 17 / 16 | 0 / 0 |
| 500 ms | 31 / 32 | 0 / 0 |
| 750 ms | 48 / 46 | 16 / 14 |
| 1 s | 62 / 61 | 40 / 39 |
| 2 s | 121 / 121 | 137 / 139 |
| 4 s | 242 / 242 | 340 / 340 |

All twelve runs passed with zero corrections, at most six steps of local replay and 2,566 matching
host ticks. A [deterministic test](../../crates/game/src/net/tests/prediction.rs) also checks a jump
on resuming. Without a recent checkpoint the guest waits for one.

In two more runs with eight players, guest 4 stopped for 1.25 s after scoring. Player 3 left and a
fresh invitation admitted player 9. Both guests saw the changed roster and moved up on their first
resumed update, 76 host ticks later. They reset once. Both host recordings matched all 441 ticks.

The offline `pace` comparison against `4208a3e` passed the 5% threshold. Medians were 7.507 → 7.361 ms
to first answer, 128.0 → 125.3 ms to first picture, 0.214 → 0.219 ms per tick between pictures, 9,523 →
9,985 ticks/s without pictures, 1.282 → 1.283 ms per picture on the processor and 7.044 → 7.058 ms on
the graphics card.

## Development and packaged peers in one room

The 2D starter has an empty asset folder. In development, the first score used to start the asset
watcher on the game thread during sound lookup. A timing probe caught a 5.428 s watcher startup
on tick 142. In five of ten runs the packaged guest had yet to see the score when it checked
after 122 updates. The host had stopped advancing. Prediction on the guest reached its limit.

The room now keeps the cooked asset index that both peers checked. To repeat the test, build
the same starter with development features and with `--no-default-features --features packaged`.
Use the exported pack and the one-second pause procedure above, with one process of each kind.
Both starters passed with either build hosting. All 801 host ticks replayed correctly offline.

Another 20 runs used the 2D development host and a packaged guest. Each guest predicted the new
direction on the first resumed update and saw one point with zero corrections. All 3,769 host ticks
replayed offline. The interval from the last headless host callback before scoring to the first one
with the new score covered one tick in every run. It took 15.805 ms at the median, 19.671 ms at p95
(nearest rank) and 22.888 ms at most. This includes waiting for the next tick and scheduling by macOS.
The time spent looking up the sound is only part of that interval.

A variant of the 3D starter used a shared speed table with a compiled value of 6. An invalid speed
stopped the development host before it listened. A speed of 4 prevented admission with either build
hosting. Removing the override or supplying the compiled text with Windows line endings allowed all
four matches. Changing the file to 3 after admission left both players at 6. Each guest moved on the
first sample, scored one point and saw zero corrections. Each host verified its recording.

Another variant had three tables. The first picked an entry added in the second. That entry selected
the third table, whose speed enabled the movement keys. Development and packaged builds had different
defaults. With either build hosting, both accepted matching files with LF or CRLF endings. The host and
guest could both steer. All four attempts with the original defaults, before and after removing the
overrides, failed before the guest received a pawn.

In a separate packaged check, the guest test waited for exactly 60 confirmed ticks before releasing a
key. A 45 ms pause made the count jump from 58 to 62, so the test kept pressing the key. With a single
release at or after the target, each guest came to rest at the position predicted by its 63 movement
samples. In ten more runs per starter without the pause, all 20 guests stopped within 0.001 metres of
the position expected from the sampled inputs. Both sides saw one point in every run.

The offline `pace` comparison with `4208a3e` passed the 5% threshold. Medians were 7.278 → 7.198 ms
to first answer, 119.2 → 116.7 ms to first picture, 0.198 → 0.202 ms per tick between pictures, 10,142 →
10,089 ticks/s without pictures, 1.160 → 1.131 ms per picture on the processor and 7.115 → 7.160 ms on
the graphics card. The gate uses paired comparisons. Noise on time to first picture was 7.1%.

## Rewinding through a membership change

Repeat the eight-player test with seed 235 above through tick 240. At tick 72 during the interruption,
take an extra branch in one run. Disable prediction on guest 2, restore a clean 50 ms link, remove
guest 3, advance 10 ticks and admit guest 9. After another 24 ticks hold right on guest 9, advance 66
and verify the branch. Use `back 100` to return to tick 72 and continue the original test.

In both runs remove guest 3 at tick 240. Admit guest 9 ten ticks later with 200 ms round trip, ±15 ms
jitter, 5% loss and 10% duplication. At tick 298 hold right on guest 9 and up on guest 8 for 45 ticks,
then release both and wait 112 ticks. Save a host recording and a guest trace. Repeat for guests 2 and 9.

For both starters, rewinding produced byte-identical recordings and traces to the run without that
branch. All eight traces and their host recordings replayed through tick 455. Guest 2 reported six
corrections and one resync. Guest 9 reported neither, with a maximum of 15 replayed steps.

## Two full rooms on a private relay

One test relay on loopback served a packaged 3D room and a packaged 2D room at the same time.
The test entry points used `Route::Internet` with `relay_only: true`. A test copy of the transport
trusted only the temporary relay certificate. The game code and wire protocol were unchanged.
Both rooms reached eight players with 14 guest connections in total. This checks simultaneous
rooms on one service. It does not estimate maximum capacity.

Both rooms repeated the 1.25 s pause, departure and late join. All 16 guest processes, including
the two replacements, moved on the first sample, saw the point and reported zero corrections.
Neither host nor any guest observed a direct path. The two paused guests advanced 77 host ticks
on the first update, saw the new rosters and changed direction. Offline replay matched 245 and
246 ticks respectively.

| Guest totals at exit, bytes | Game sent | Game received | QUIC sent | QUIC received |
| --- | ---: | ---: | ---: | ---: |
| 3D | 26,866 | 267,385 | 178,289 | 416,667 |
| 2D | 26,824 | 196,226 | 177,317 | 343,118 |

Each row sums eight guests over their different lifetimes. A guest that paused discarded some
incoming datagrams before the game read them. The transport counts include the connection
handshake and protocol traffic and exclude the outer relay framing.

## Movement through a delayed relay

The same packaged starters ran separately, two processes at a time. A loopback test put a fixed
delay on each leg of the encrypted stream to the private relay. A round trip crosses four legs.
The relay and both endpoints ran on this Mac. After the guest obtained its first motor, it pressed
right at local update 24, reversed at 44 and 56, then released at 118. Measure the change in velocity
on the guest. Read the smoothed RTT from `stats.route` at updates 16 through 180 inclusive.

| Delay per leg | Median RTT, 3D / 2D | p95 RTT, 3D / 2D | Deepest replay, 3D / 2D |
| --- | ---: | ---: | ---: |
| 0 ms | 5.0 / 3.9 ms | 7.2 / 3.9 ms | 0 / 3 ticks |
| 10 ms | 45.5 / 45.0 ms | 49.5 / 45.9 ms | 6 / 5 ticks |
| 23 ms | 97.3 / 96.9 ms | 99.0 / 98.5 ms | 9 / 9 ticks |
| 48 ms | 196.4 / 196.7 ms | 197.8 / 197.8 ms | 14 / 15 ticks |

All 32 changes affected velocity on the next guest update. Every run ended at rest with one
confirmed point, zero corrections and zero resets. All 2,021 host ticks replayed correctly.
These are headless simulation measurements. The test adds no deliberate loss or jitter and
does not measure a display, a public relay or the chance of reaching a peer across routers.

For a second run at each delay, keep the guest stepping and hold the encrypted traffic in both
directions for one second at update 45. The guest held right from 24, changed to left at 72 during
the interruption, returned to right at 139 and released at 229. Its confirmed tick, predicted tick
and position were the same at updates 90 and 102. The guest still saw zero points at update 134 after traffic resumed.

Measure from the scheduled end of the hold until the guest again had a predicted motor with negative
velocity after the reset. This took 16.0–68.2 ms across the eight runs. Each guest reset once. None
predicted more than 23 ticks ahead of its latest confirmed view or replayed more than 23 steps.
Every run ended with one confirmed point, and all 3,016 host ticks matched offline. The relay held
bytes on an established connection. A provider disconnect or a change of network can behave differently.

Two repeats of the two full rooms and the 16 delayed sessions matched another 5,504 and 5,503 host
ticks offline. All 32 changes in each batch again affected the next guest update. After the one-second
hold the first predicted reversal took 10.4–91.3 ms in one batch and 9.4–69.4 ms in the other.
In the last batch two of eight interrupted guests reset twice as the backlog arrived in stages.
The 2D guest with no added delay first reversed in 9.4 ms but had no predicted motor at updates 107
and 110. Prediction had returned by update 115. Time to the first reversal can understate a disruption.

## Keeping inputs through a burst of snapshots

Repeat the one-second interruption above at 0 and 23 ms per leg. Release the backlog at once,
then repeat holding the final 50, 100, 150, 200 or 350 ms of traffic for 36 ms longer. That gives
24 runs across both starters. Log every guest update from 105 through 137. A sustained reversal
starts at the first update with a predicted motor and negative horizontal velocity that both persist
through update 137. Time it from the scheduled end of the one-second hold. Use nearest rank for p95.

On `31d176c`, with logging at each restart, the first reversal always came within 53 ms. In one
run the guest had sent through tick 184, the latest host view was for 177 and the delay estimate
moved the target to 195. Restarting there discarded seven pending inputs. With the same feedback
the [guest](../../crates/game/src/net/live/guest.rs) now sends 185 and 186, preserving recent copies
for retransmission. Starting over requires evidence that the host has advanced past the last target.
A [test](../../crates/game/src/net/tests/prediction.rs) drops a jump packet and delivers its copy
after the delay changes.

| After the interruption | Before | With pending inputs retained |
| --- | ---: | ---: |
| Runs that lost the motor after first reversing | 8 / 24 | 0 / 24 |
| Updates without the motor after first reversing | 44 | 0 |
| Median time to sustained reversal | 42.5 ms | 29.0 ms |
| p95 | 217.7 ms | 54.6 ms |
| Maximum | 254.8 ms | 62.3 ms |
| Restarts across all runs | 42 | 33 |
| Host ticks verified offline | 8,520 | 8,534 |

The table compares two complete runs of the 24 cases. The earlier guest could clear its history
before comparing a prediction with the host. It reported zero corrections. The revised guest
reported 11 corrections in total, at most four in one run. Every run in the table ended at rest
with one point on both peers.

## When the round trip changes

During development a second experiment also stopped the guest for one second at update 102.
On resuming it ran eight updates in a batch. It had a 589 ms round trip estimate and a view for tick 231.
It started with tick 250, then sent tick 254 before the host had moved past 237. The host's queue
covered ticks 238 through 253 and the connection closed. Simply clipping the target to 16 ticks
after the latest view broke a steady 261 ms link. The guest made 32 corrections in 180 updates and
never scored.

The live guest now stops at the later of the desired target and the end of that window. Reducing the
delay on all four legs to zero when the connection recovered still exposed an early arrival, tick 296
when the host was about to step 276. The [live host](../../crates/game/src/net/live/server.rs)
can now hold those bytes for up to nine ticks. A nearer input can pass them. The simulation still
admits only 16 ticks, checks each input and plays at most one move per player per tick.

Both starters repeated the combined interruption and pause with 350 ms of traffic held for that
extra 36 ms. At 0, 10, 23, 48 and 64 ms per leg, all ten guests stayed connected, changed direction
and saw one confirmed point. No guest needed more than 25 replay steps. The host recordings matched
all 4,423 ticks offline. Repeating those ten cases with the added delay removed at the end of
the network interruption gave another 4,358 matching ticks. None of the 20 guests disconnected
during play or needed a correction.

For a change of speed without a pause, remove the 64 ms delay from each leg at the same time
as one of the four inputs, once per input per starter. The measured round trip was 261–277 ms at
the change and 4–8 ms at the end. Each of the 32 inputs affected velocity on the next guest update.
There were no corrections or restarts. All 2,605 ticks replayed. This changes timing on the same
connection. The separate transport test above exercises the change from a relay to a direct path.

In a separate attempt the test driver paused for 1.69 s after update 129. It then ran about 100
updates back to back. The right press and release both fell in that burst and the guest missed the
point. To check this with the engine's timing, use [Clock](../../crates/sim/src/clock.rs) and force
a 1.69 s pause at that update. Repeat at 0 and 23 ms per leg, with either a single release of the
network backlog or the last 200 ms delayed another 36 ms. The clock gave up 94 or 95 steps and ran
eight. All eight guests reached the point and came to rest. The 3,590 host ticks matched offline.

For a steady link, repeat the four changes of direction and speed above. With 0, 10, 23, 48, 58 and
64 ms added per leg, the median round trip ranged from 3.8 to 263.0 ms. All 48 changes affected
velocity on the next local update. All twelve runs ended with one point, zero corrections, zero resets
and at most 20 replayed steps. The host recordings matched all 3,366 ticks offline. These tests still
used encrypted traffic through the private relay on one Mac.

With only the one-second network interruption at the original four delays, the eight guests first
reversed in 5.4–71.2 ms. One restarted twice. All eight finished with one point and no corrections.
All 2,984 ticks verified. The simultaneous eight-player sessions on one relay also passed, with
all 16 guests including replacements moving on the first sample and 489 matching host ticks.

The offline `pace` comparison against `4208a3e` passed. Medians were 9.565 → 9.688 ms to first answer,
185.4 → 195.9 ms to first picture, 0.264 → 0.268 ms per tick between pictures, 7,808 → 7,682 ticks/s
without pictures, 1.588 → 1.604 ms per picture on the processor and 6.935 → 6.516 ms on the graphics
card. The paired estimate for the first picture was 5.8% slower with 7.9% noise. On a repeat, the first picture
went from 140.0 to 142.6 ms. The noisiest comparison was 0.197 → 0.200 ms per tick between pictures
with an 8.0% paired difference and 10.4% noise. Neither run flagged a consistent slowdown.
