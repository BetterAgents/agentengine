# Multiplayer checks on the Mac mini

26 December 2026. Apple M5 Pro, macOS 27.2.1, Rust 1.100.1. Release builds. Other builds shared the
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
