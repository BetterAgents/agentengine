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
