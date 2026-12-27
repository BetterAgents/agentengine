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
