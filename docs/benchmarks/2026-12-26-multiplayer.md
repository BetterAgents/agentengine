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
